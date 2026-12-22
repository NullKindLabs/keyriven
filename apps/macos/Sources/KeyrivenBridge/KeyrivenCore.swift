import CKeyrivenCore
import Foundation

/// Errors surfaced by the shared Rust core bridge.
public enum KeyrivenCoreError: Error, LocalizedError, Equatable {
    case unavailable
    case encodingFailed
    case callFailed(String)

    public var errorDescription: String? {
        switch self {
        case .unavailable:
            return "The shared Keyriven core could not be started."
        case .encodingFailed:
            return "The request could not be encoded."
        case .callFailed(let call):
            return "The shared Keyriven core rejected the \(call) call."
        }
    }
}

/// Native-discovered application passed to the Rust ranker.
public struct CoreApp: Codable, Equatable {
    public var id: String
    public var name: String
    public var subtitle: String
    public var keywords: [String]
    public var iconRef: String
    public var launchTarget: String

    public init(
        id: String,
        name: String,
        subtitle: String = "",
        keywords: [String] = [],
        iconRef: String = "",
        launchTarget: String = ""
    ) {
        self.id = id
        self.name = name
        self.subtitle = subtitle
        self.keywords = keywords
        self.iconRef = iconRef
        self.launchTarget = launchTarget
    }
}

/// File candidate supplied by Spotlight (or a native file index).
public struct CoreFile: Codable, Equatable {
    public var path: String
    public var subtitle: String

    public init(path: String, subtitle: String = "") {
        self.path = path
        self.subtitle = subtitle
    }
}

public enum CoreResultKind: String {
    case app
    case file
    case calculator
    case ai
    case hint
}

public enum CoreAction: String {
    case launchApp = "launch_app"
    case openFile = "open_file"
    case askAi = "ask_ai"
    case copy
    case none
}

/// One row produced by the Rust core. Titles, subtitles and ranking are never
/// computed in Swift; this is rendered as-is.
public struct CoreResult: Codable, Equatable, Identifiable {
    public var id: String
    public var kind: String
    public var title: String
    public var subtitle: String
    public var action: String
    public var value: String
    public var iconRef: String
    public var score: Int64
    public var actionable: Bool

    public init(
        id: String,
        kind: String,
        title: String,
        subtitle: String,
        action: String,
        value: String,
        iconRef: String,
        score: Int64,
        actionable: Bool
    ) {
        self.id = id
        self.kind = kind
        self.title = title
        self.subtitle = subtitle
        self.action = action
        self.value = value
        self.iconRef = iconRef
        self.score = score
        self.actionable = actionable
    }

    public var resultKind: CoreResultKind {
        CoreResultKind(rawValue: kind) ?? .hint
    }

    public var resultAction: CoreAction {
        CoreAction(rawValue: action) ?? .none
    }
}

/// Envelope returned by the core for one query.
public struct CoreSearchResponse: Codable, Equatable {
    public var mode: String
    public var query: String
    public var results: [CoreResult]
    public var fileQuery: String?
    public var filesReady: Bool
    public var error: String?

    public var isError: Bool {
        mode == "error" || error != nil
    }
}

/// Portable BYOK AI defaults returned by the shared Rust core.
public struct CoreAiDefaults: Codable, Equatable {
    public var baseUrl: String
    public var model: String
}

/// Prepared AI request from the shared Rust core. The API key is never part
/// of this payload; native clients attach it only to the configured endpoint.
public struct CoreAiPrepared: Codable, Equatable {
    public var question: String
    public var endpoint: String
    public var bodyJson: String
    /// True only for the official OpenCode Go Chat Completions endpoint.
    public var goEndpoint: Bool
}

/// Readable error produced by the portable AI helpers. Messages never contain
/// the API key, the question or the provider response body.
public struct KeyrivenAiFailure: Error, LocalizedError, Equatable {
    public let message: String

    public init(_ message: String) {
        self.message = message
    }

    public var errorDescription: String? {
        message
    }
}

private struct AiDefaultsEnvelope: Decodable {
    let ok: Bool
    let baseUrl: String?
    let model: String?
    let error: String?
}

private struct AiPreparedEnvelope: Decodable {
    let ok: Bool
    let question: String?
    let endpoint: String?
    let bodyJson: String?
    let goEndpoint: Bool?
    let error: String?
}

private struct AiAnswerEnvelope: Decodable {
    let ok: Bool
    let answer: String?
    let error: String?
}

private struct AiErrorMessageEnvelope: Decodable {
    let ok: Bool
    let message: String?
    let error: String?
}

private struct AiPreparePayload: Encodable {
    let query: String
    let baseUrl: String
    let model: String
}

/// Portable BYOK AI shaping exposed by the shared Rust core. No network I/O
/// and no API key ever enter the core; native code performs the async request.
public enum KeyrivenAi {
    public static func defaults() throws -> CoreAiDefaults {
        guard let raw = keyriven_core_ai_defaults() else {
            throw KeyrivenAiFailure("AI defaults are unavailable from the shared core")
        }
        defer { keyriven_core_string_free(raw) }
        guard let envelope = try? JSONDecoder().decode(
            AiDefaultsEnvelope.self,
            from: Data(String(cString: raw).utf8)
        ), envelope.ok, let baseUrl = envelope.baseUrl, let model = envelope.model else {
            throw KeyrivenAiFailure("AI defaults are unavailable from the shared core")
        }
        return CoreAiDefaults(baseUrl: baseUrl, model: model)
    }

    public static func prepare(query: String, baseUrl: String, model: String) throws -> CoreAiPrepared {
        let payload = AiPreparePayload(query: query, baseUrl: baseUrl, model: model)
        guard let data = try? JSONEncoder().encode(payload),
              let json = String(data: data, encoding: .utf8)
        else {
            throw KeyrivenAiFailure("AI request could not be encoded")
        }
        guard let raw = json.withCString({ keyriven_core_ai_prepare($0) }) else {
            throw KeyrivenAiFailure("AI request could not be prepared")
        }
        defer { keyriven_core_string_free(raw) }
        guard let envelope = try? JSONDecoder().decode(
            AiPreparedEnvelope.self,
            from: Data(String(cString: raw).utf8)
        ) else {
            throw KeyrivenAiFailure("AI request could not be prepared")
        }
        guard envelope.ok,
              let question = envelope.question,
              let endpoint = envelope.endpoint,
              let bodyJson = envelope.bodyJson
        else {
            throw KeyrivenAiFailure(envelope.error ?? "AI request could not be prepared")
        }
        return CoreAiPrepared(
            question: question,
            endpoint: endpoint,
            bodyJson: bodyJson,
            goEndpoint: envelope.goEndpoint ?? false
        )
    }

    public static func parseResponse(_ body: String) throws -> String {
        guard let raw = body.withCString({ keyriven_core_ai_parse_response($0) }) else {
            throw KeyrivenAiFailure("Unexpected AI response")
        }
        defer { keyriven_core_string_free(raw) }
        guard let envelope = try? JSONDecoder().decode(
            AiAnswerEnvelope.self,
            from: Data(String(cString: raw).utf8)
        ) else {
            throw KeyrivenAiFailure("Unexpected AI response")
        }
        guard envelope.ok, let answer = envelope.answer else {
            throw KeyrivenAiFailure(envelope.error ?? "Unexpected AI response")
        }
        return answer
    }

    /// Safe, bounded HTTP failure description from the shared core. Only short
    /// provider error type/code tokens may be appended; raw body, key, question
    /// and provider message text are never echoed.
    public static func httpErrorMessage(status: Int, body: String) -> String {
        let fallback = "AI provider returned HTTP \(status) — check base URL, model and key"
        guard status >= 0, status <= Int(UInt32.max) else { return fallback }
        guard let raw = body.withCString({
            keyriven_core_ai_http_error(UInt32(status), $0)
        }) else {
            return fallback
        }
        defer { keyriven_core_string_free(raw) }
        guard let envelope = try? JSONDecoder().decode(
            AiErrorMessageEnvelope.self,
            from: Data(String(cString: raw).utf8)
        ), envelope.ok, let message = envelope.message, !message.isEmpty else {
            return fallback
        }
        return message
    }
}

private struct SearchRequestPayload: Encodable {
    let query: String
    let files: [CoreFile]
    let filesReady: Bool
    let useIndexedFiles: Bool
    let maxResults: Int
    let now: UInt64
}

private struct CatalogPayload: Encodable {
    let apps: [CoreApp]
}

private struct FileIndexPayload: Encodable {
    let files: [CoreFile]
}

/// Thin Swift wrapper over the C ABI exported by the shared Rust crate.
/// All routing, calculation, ranking and frecency state stays in Rust.
public final class KeyrivenCore {
    private let handle: OpaquePointer

    public static var version: String {
        guard let pointer = keyriven_core_version() else { return "" }
        return String(cString: pointer)
    }

    public init(usagePath: String? = nil) throws {
        let created: OpaquePointer?
        if let usagePath = usagePath {
            created = usagePath.withCString { keyriven_core_new($0) }
        } else {
            created = keyriven_core_new(nil)
        }
        guard let created = created else {
            throw KeyrivenCoreError.unavailable
        }
        handle = created
    }

    deinit {
        keyriven_core_free(handle)
    }

    public func setCatalog(_ apps: [CoreApp]) throws {
        let json = try Self.encode(CatalogPayload(apps: apps))
        let status = json.withCString { keyriven_core_set_catalog(handle, $0) }
        guard status == 0 else {
            throw KeyrivenCoreError.callFailed("set_catalog")
        }
    }

    public func setFiles(_ files: [CoreFile]) throws {
        let json = try Self.encode(FileIndexPayload(files: files))
        let status = json.withCString { keyriven_core_set_files(handle, $0) }
        guard status == 0 else {
            throw KeyrivenCoreError.callFailed("set_files")
        }
    }

    public func search(
        query: String,
        files: [CoreFile] = [],
        filesReady: Bool = true,
        useIndexedFiles: Bool = false,
        maxResults: Int = 6,
        now: UInt64 = UInt64(Date().timeIntervalSince1970)
    ) throws -> CoreSearchResponse {
        let payload = SearchRequestPayload(
            query: query,
            files: files,
            filesReady: filesReady,
            useIndexedFiles: useIndexedFiles,
            maxResults: maxResults,
            now: now
        )
        let json = try Self.encode(payload)
        guard let raw = json.withCString({ keyriven_core_search(handle, $0) }) else {
            throw KeyrivenCoreError.callFailed("search")
        }
        defer { keyriven_core_string_free(raw) }
        let text = String(cString: raw)
        guard let data = text.data(using: .utf8) else {
            throw KeyrivenCoreError.callFailed("search")
        }
        do {
            return try JSONDecoder().decode(CoreSearchResponse.self, from: data)
        } catch {
            throw KeyrivenCoreError.callFailed("search")
        }
    }

    @discardableResult
    public func recordUse(
        kind: String,
        value: String,
        now: UInt64 = UInt64(Date().timeIntervalSince1970)
    ) -> Bool {
        guard kind == CoreResultKind.app.rawValue || kind == CoreResultKind.file.rawValue else {
            return false
        }
        return kind.withCString { kindPointer in
            value.withCString { valuePointer in
                keyriven_core_record_use(handle, kindPointer, valuePointer, now) == 0
            }
        }
    }

    /// Record a successful launch/open for a core-produced app or file result.
    @discardableResult
    public func recordUse(
        for result: CoreResult,
        now: UInt64 = UInt64(Date().timeIntervalSince1970)
    ) -> Bool {
        recordUse(kind: result.kind, value: result.value, now: now)
    }

    private static func encode<T: Encodable>(_ value: T) throws -> String {
        do {
            let data = try JSONEncoder().encode(value)
            guard let text = String(data: data, encoding: .utf8) else {
                throw KeyrivenCoreError.encodingFailed
            }
            return text
        } catch let error as KeyrivenCoreError {
            throw error
        } catch {
            throw KeyrivenCoreError.encodingFailed
        }
    }
}
