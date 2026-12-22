import Darwin
import Foundation
import KeyrivenBridge
import Security

// MARK: - Environment (captured once, secrets scrubbed from child processes)

enum AiRuntimeEnvironment {
    static let secretNames = ["KEYRIVEN_AI_API_KEY", "OPENAI_API_KEY"]

    private static let storage: [String: String] = {
        let snapshot = ProcessInfo.processInfo.environment
        for name in secretNames {
            _ = unsetenv(name)
        }
        return snapshot
    }()

    /// Force capture + scrub at app startup before any child process can spawn.
    static func prepare() {
        _ = storage
    }

    static var values: [String: String] {
        storage
    }
}

// MARK: - Non-secret AI settings

struct AiSettings: Equatable {
    var baseURL: String
    var model: String

    static var defaults: AiSettings {
        if let defaults = try? KeyrivenAi.defaults() {
            return AiSettings(baseURL: defaults.baseUrl, model: defaults.model)
        }
        return AiSettings(baseURL: "https://api.openai.com/v1", model: "gpt-4o-mini")
    }

    static func validateBaseURL(_ raw: String) -> String? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty {
            return "AI base URL must not be empty"
        }
        let forbidden = CharacterSet.whitespacesAndNewlines.union(.controlCharacters)
        if trimmed.rangeOfCharacter(from: forbidden) != nil {
            return "AI base URL must not contain whitespace or control characters"
        }
        guard let schemeRange = trimmed.range(of: "://") else {
            return "AI base URL must start with http:// or https://"
        }
        let scheme = trimmed[..<schemeRange.lowerBound].lowercased()
        guard scheme == "http" || scheme == "https" else {
            return "AI base URL must start with http:// or https://"
        }
        let rest = String(trimmed[schemeRange.upperBound...])
        if rest.isEmpty {
            return "AI base URL has no valid host"
        }
        let authorityEnd = rest.firstIndex(where: { $0 == "/" || $0 == "?" || $0 == "#" }) ?? rest.endIndex
        let authority = String(rest[..<authorityEnd])
        if authority.isEmpty {
            return "AI base URL has no valid host"
        }
        if authority.contains("@") {
            return "AI base URL must not contain credentials"
        }
        let host: String
        if authority.hasPrefix("[") {
            guard let close = authority.firstIndex(of: "]") else {
                return "AI base URL has no valid host"
            }
            host = String(authority[authority.index(after: authority.startIndex)..<close])
        } else {
            host = String(authority.split(separator: ":", maxSplits: 1, omittingEmptySubsequences: false).first ?? "")
        }
        if host.isEmpty || host.rangeOfCharacter(from: forbidden) != nil {
            return "AI base URL has no valid host"
        }
        let tail = String(rest[authorityEnd...])
        if tail.contains("?") || tail.contains("#") {
            return "AI base URL must not include a query or fragment"
        }
        return nil
    }

    static func validateModel(_ raw: String) -> String? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty {
            return "AI model must not be empty"
        }
        if trimmed.utf8.count > 200 || trimmed.rangeOfCharacter(from: .controlCharacters) != nil {
            return "AI model is invalid"
        }
        return nil
    }
}

/// Persists only the non-secret endpoint/model in UserDefaults. The API key is
/// never written here.
final class AiSettingsStore {
    static let baseURLKey = "KeyrivenAiBaseURL"
    static let modelKey = "KeyrivenAiModel"

    private let defaults: UserDefaults

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
    }

    func load() -> AiSettings {
        let fallback = AiSettings.defaults
        let base = defaults.string(forKey: Self.baseURLKey)?
            .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let model = defaults.string(forKey: Self.modelKey)?
            .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return AiSettings(
            baseURL: base.isEmpty ? fallback.baseURL : base,
            model: model.isEmpty ? fallback.model : model
        )
    }

    func save(_ settings: AiSettings) {
        guard AiSettings.validateBaseURL(settings.baseURL) == nil,
              AiSettings.validateModel(settings.model) == nil
        else {
            return
        }
        defaults.set(settings.baseURL, forKey: Self.baseURLKey)
        defaults.set(settings.model, forKey: Self.modelKey)
    }
}

// MARK: - Secure key storage

protocol AiSecretStoring: AnyObject {
    func loadKey() throws -> String?
    func saveKey(_ key: String) throws
    func deleteKey() throws
}

enum AiSecretStoreError: LocalizedError {
    case keychain(OSStatus)

    var errorDescription: String? {
        switch self {
        case .keychain(let status):
            return "Keychain error \(status)"
        }
    }
}

/// Stores the API key as a generic password in the user's macOS Keychain.
/// Secrets are never written to preferences, files, logs or error messages.
final class KeychainAiSecretStore: AiSecretStoring {
    private let service = "io.github.prakhar-1005.keyriven.ai"
    private let account = "api-key"

    func loadKey() throws -> String? {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
            kSecReturnData as String: true,
            kSecMatchLimit as String: kSecMatchLimitOne,
        ]
        var item: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &item)
        if status == errSecItemNotFound {
            return nil
        }
        guard status == errSecSuccess else {
            throw AiSecretStoreError.keychain(status)
        }
        guard let data = item as? Data,
              let key = String(data: data, encoding: .utf8),
              !key.isEmpty
        else {
            return nil
        }
        return key
    }

    func saveKey(_ key: String) throws {
        let data = Data(key.utf8)
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
        let attributes: [String: Any] = [
            kSecValueData as String: data,
        ]
        let updateStatus = SecItemUpdate(query as CFDictionary, attributes as CFDictionary)
        if updateStatus == errSecItemNotFound {
            var add = query
            add[kSecValueData as String] = data
            add[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
            let addStatus = SecItemAdd(add as CFDictionary, nil)
            guard addStatus == errSecSuccess else {
                throw AiSecretStoreError.keychain(addStatus)
            }
        } else if updateStatus != errSecSuccess {
            throw AiSecretStoreError.keychain(updateStatus)
        }
    }

    func deleteKey() throws {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
        let status = SecItemDelete(query as CFDictionary)
        if status != errSecSuccess && status != errSecItemNotFound {
            throw AiSecretStoreError.keychain(status)
        }
    }
}

// MARK: - Configuration resolution

enum AiKeySource: Equatable {
    case keyrivenEnvironment
    case openAIEnvironment
    case secureStore
    case missing
}

struct AiConfig: Equatable {
    let baseURL: String
    let model: String
    let apiKey: String?
    let keySource: AiKeySource
}

enum AiConfigResolver {
    static let missingKeyMessage =
        "No AI API key: set KEYRIVEN_AI_API_KEY in the environment or add one in Settings (Keyriven never stores it in plaintext)"

    static func resolve(
        settings: AiSettings,
        secretStore: AiSecretStoring,
        environment: [String: String] = AiRuntimeEnvironment.values
    ) -> AiConfig {
        func envValue(_ name: String) -> String? {
            guard let value = environment[name],
                  !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            else {
                return nil
            }
            return value
        }
        let defaults = AiSettings.defaults
        let baseURL = envValue("KEYRIVEN_AI_BASE_URL")
            ?? (settings.baseURL.isEmpty ? defaults.baseURL : settings.baseURL)
        let model = envValue("KEYRIVEN_AI_MODEL")
            ?? (settings.model.isEmpty ? defaults.model : settings.model)
        if let key = envValue("KEYRIVEN_AI_API_KEY") {
            return AiConfig(baseURL: baseURL, model: model, apiKey: key, keySource: .keyrivenEnvironment)
        }
        if let key = envValue("OPENAI_API_KEY") {
            return AiConfig(baseURL: baseURL, model: model, apiKey: key, keySource: .openAIEnvironment)
        }
        if let stored = try? secretStore.loadKey(), !stored.isEmpty {
            return AiConfig(baseURL: baseURL, model: model, apiKey: stored, keySource: .secureStore)
        }
        return AiConfig(baseURL: baseURL, model: model, apiKey: nil, keySource: .missing)
    }
}

// MARK: - Stale-result tracker

struct AiRequestTracker: Equatable {
    private var generation: UInt64 = 0
    private var pending: UInt64?

    var isPending: Bool {
        pending != nil
    }

    mutating func begin() -> UInt64 {
        let next = nextGeneration()
        pending = next
        return next
    }

    mutating func invalidate() {
        _ = nextGeneration()
        pending = nil
    }

    func isCurrent(_ value: UInt64) -> Bool {
        pending == value && value == generation
    }

    mutating func complete(_ value: UInt64) -> Bool {
        guard isCurrent(value) else { return false }
        pending = nil
        return true
    }

    private mutating func nextGeneration() -> UInt64 {
        generation = generation &+ 1
        if generation == 0 {
            generation = 1
        }
        return generation
    }
}

// MARK: - Async cancellable transport

protocol AiCancellable: AnyObject {
    func cancel()
}

final class NoopAiCancellable: AiCancellable {
    func cancel() {}
}

protocol AiRequesting: AnyObject {
    @discardableResult
    func ask(
        query: String,
        config: AiConfig,
        completion: @escaping (Result<String, KeyrivenAiFailure>) -> Void
    ) -> AiCancellable
}

/// One cancellable URLSession request. Redirects are refused (returning the
/// 3xx status as a readable error) so the Authorization header can never be
/// forwarded to a different endpoint, and only the configured endpoint is
/// contacted. Response bodies are bounded before parsing.
final class AiHTTPRequest: NSObject, URLSessionDataDelegate, AiCancellable, @unchecked Sendable {
    static let maxResponseBytes = 256 * 1024
    static let maxErrorBodyBytes = 8 * 1024

    private var session: URLSession?
    private var task: URLSessionDataTask?
    private let completion: (Result<Data, KeyrivenAiFailure>) -> Void
    private var buffer = Data()
    private var failureStatus: Int?
    private var failureBody = Data()
    private var failureBodyTooLarge = false
    private var finished = false

    init(
        request: URLRequest,
        configuration: URLSessionConfiguration,
        completion: @escaping (Result<Data, KeyrivenAiFailure>) -> Void
    ) {
        self.completion = completion
        super.init()
        let session = URLSession(configuration: configuration, delegate: self, delegateQueue: nil)
        self.session = session
        let task = session.dataTask(with: request)
        self.task = task
        task.resume()
    }

    func cancel() {
        guard !finished else { return }
        finished = true
        task?.cancel()
        task = nil
        session?.invalidateAndCancel()
        session = nil
        buffer.removeAll(keepingCapacity: false)
        failureBody.removeAll(keepingCapacity: false)
    }

    func urlSession(
        _ session: URLSession,
        task: URLSessionTask,
        willPerformHTTPRedirection response: HTTPURLResponse,
        newRequest request: URLRequest,
        completionHandler: @escaping (URLRequest?) -> Void
    ) {
        finish(.failure(KeyrivenAiFailure(
            KeyrivenAi.httpErrorMessage(status: response.statusCode, body: "")
        )))
        task.cancel()
        completionHandler(nil)
    }

    func urlSession(
        _ session: URLSession,
        dataTask: URLSessionDataTask,
        didReceive response: URLResponse,
        completionHandler: @escaping (URLSession.ResponseDisposition) -> Void
    ) {
        guard !finished else {
            completionHandler(.cancel)
            return
        }
        guard let http = response as? HTTPURLResponse else {
            finish(.failure(KeyrivenAiFailure("AI request failed: invalid provider response")))
            completionHandler(.cancel)
            return
        }
        if !(200...299).contains(http.statusCode) {
            failureStatus = http.statusCode
        }
        completionHandler(.allow)
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        guard !finished else { return }
        if let status = failureStatus {
            if failureBodyTooLarge { return }
            if failureBody.count + data.count > Self.maxErrorBodyBytes {
                failureBodyTooLarge = true
                failureBody.removeAll(keepingCapacity: false)
                finish(.failure(KeyrivenAiFailure(
                    KeyrivenAi.httpErrorMessage(status: status, body: "")
                )))
                dataTask.cancel()
                return
            }
            failureBody.append(data)
            return
        }
        if buffer.count + data.count > Self.maxResponseBytes {
            finish(.failure(KeyrivenAiFailure("Unexpected AI response: response is too large")))
            dataTask.cancel()
            return
        }
        buffer.append(data)
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        guard !finished else { return }
        if let status = failureStatus {
            let body = failureBodyTooLarge
                ? ""
                : String(decoding: failureBody, as: UTF8.self)
            finish(.failure(KeyrivenAiFailure(
                KeyrivenAi.httpErrorMessage(status: status, body: body)
            )))
            return
        }
        guard let error = error else {
            finish(.success(buffer))
            return
        }
        let nsError = error as NSError
        if nsError.domain == NSURLErrorDomain && nsError.code == NSURLErrorTimedOut {
            finish(.failure(KeyrivenAiFailure("AI request failed: timed out after 30s")))
        } else if nsError.domain == NSURLErrorDomain && nsError.code == NSURLErrorCancelled {
            cancel()
        } else {
            finish(.failure(KeyrivenAiFailure("AI request failed: could not reach provider")))
        }
    }

    private func finish(_ result: Result<Data, KeyrivenAiFailure>) {
        guard !finished else { return }
        finished = true
        buffer.removeAll(keepingCapacity: false)
        failureBody.removeAll(keepingCapacity: false)
        task = nil
        session?.finishTasksAndInvalidate()
        session = nil
        completion(result)
    }
}

/// Async BYOK client: portable request/response shaping comes from the shared
/// Rust core; HTTP + secure key handling stay native. No logging, no redirects,
/// bounded responses, cancellable requests and no query history.
final class AiClient: AiRequesting {
    static let timeoutSeconds: TimeInterval = 30
    /// Documented client identification sent only to the official OpenCode Go
    /// Chat Completions endpoint (mirrors shared Rust `USER_AGENT`).
    static let userAgent = "Keyriven/0.1.0"
    static let goSessionHeader = "x-opencode-session"

    private let configuration: URLSessionConfiguration
    /// One opaque random ID per app session/conversation boundary; reused for
    /// Go requests from this client and never persisted or logged.
    private let goSessionId: String

    init(
        configuration: URLSessionConfiguration = AiClient.makeConfiguration(),
        goSessionId: String = AiClient.makeGoSessionId()
    ) {
        self.configuration = configuration
        self.goSessionId = goSessionId
    }

    static func makeGoSessionId() -> String {
        UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()
    }

    static func makeConfiguration() -> URLSessionConfiguration {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.timeoutIntervalForRequest = timeoutSeconds
        configuration.timeoutIntervalForResource = timeoutSeconds
        configuration.requestCachePolicy = .reloadIgnoringLocalCacheData
        configuration.urlCache = nil
        configuration.httpCookieStorage = nil
        configuration.httpShouldSetCookies = false
        configuration.urlCredentialStorage = nil
        return configuration
    }

    @discardableResult
    func ask(
        query: String,
        config: AiConfig,
        completion: @escaping (Result<String, KeyrivenAiFailure>) -> Void
    ) -> AiCancellable {
        guard let key = config.apiKey, !key.isEmpty else {
            deliver(.failure(KeyrivenAiFailure(AiConfigResolver.missingKeyMessage)), to: completion)
            return NoopAiCancellable()
        }
        let prepared: CoreAiPrepared
        do {
            prepared = try KeyrivenAi.prepare(query: query, baseUrl: config.baseURL, model: config.model)
        } catch let failure as KeyrivenAiFailure {
            deliver(.failure(failure), to: completion)
            return NoopAiCancellable()
        } catch {
            deliver(.failure(KeyrivenAiFailure("AI request could not be prepared")), to: completion)
            return NoopAiCancellable()
        }
        guard let endpoint = URL(string: prepared.endpoint),
              let scheme = endpoint.scheme?.lowercased(),
              scheme == "http" || scheme == "https"
        else {
            deliver(.failure(KeyrivenAiFailure("AI base URL has no valid host")), to: completion)
            return NoopAiCancellable()
        }
        var request = URLRequest(url: endpoint)
        request.httpMethod = "POST"
        request.timeoutInterval = Self.timeoutSeconds
        request.cachePolicy = .reloadIgnoringLocalCacheData
        request.setValue("Bearer \(key)", forHTTPHeaderField: "Authorization")
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        if prepared.goEndpoint {
            request.setValue(Self.userAgent, forHTTPHeaderField: "User-Agent")
            request.setValue(goSessionId, forHTTPHeaderField: Self.goSessionHeader)
        }
        request.httpBody = Data(prepared.bodyJson.utf8)

        return AiHTTPRequest(request: request, configuration: configuration) { [weak self] result in
            guard let self = self else { return }
            switch result {
            case .success(let data):
                do {
                    let answer = try KeyrivenAi.parseResponse(String(decoding: data, as: UTF8.self))
                    self.deliver(.success(answer), to: completion)
                } catch let failure as KeyrivenAiFailure {
                    self.deliver(.failure(failure), to: completion)
                } catch {
                    self.deliver(.failure(KeyrivenAiFailure("Unexpected AI response")), to: completion)
                }
            case .failure(let failure):
                self.deliver(.failure(failure), to: completion)
            }
        }
    }

    private func deliver(
        _ result: Result<String, KeyrivenAiFailure>,
        to completion: @escaping (Result<String, KeyrivenAiFailure>) -> Void
    ) {
        if Thread.isMainThread {
            completion(result)
        } else {
            DispatchQueue.main.async {
                completion(result)
            }
        }
    }
}
