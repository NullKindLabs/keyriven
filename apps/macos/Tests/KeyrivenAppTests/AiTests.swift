import Foundation
import KeyrivenBridge
import XCTest
@testable import KeyrivenApp

final class FakeAiSecretStore: AiSecretStoring {
    var stored: String?
    var loadError: Error?
    var saveError: Error?
    var deleteError: Error?
    private(set) var loadCount = 0
    private(set) var saveCount = 0
    private(set) var deleteCount = 0

    func loadKey() throws -> String? {
        loadCount += 1
        if let loadError = loadError {
            throw loadError
        }
        return stored
    }

    func saveKey(_ key: String) throws {
        saveCount += 1
        if let saveError = saveError {
            throw saveError
        }
        stored = key
    }

    func deleteKey() throws {
        deleteCount += 1
        if let deleteError = deleteError {
            throw deleteError
        }
        stored = nil
    }
}

final class FakeAiRequest: AiCancellable {
    private(set) var cancelCount = 0
    var onCancel: (() -> Void)?

    func cancel() {
        cancelCount += 1
        onCancel?()
    }
}

final class FakeAiRequester: AiRequesting {
    struct Call {
        let query: String
        let config: AiConfig
        let completion: (Result<String, KeyrivenAiFailure>) -> Void
        let request: FakeAiRequest
    }

    private(set) var calls: [Call] = []

    @discardableResult
    func ask(
        query: String,
        config: AiConfig,
        completion: @escaping (Result<String, KeyrivenAiFailure>) -> Void
    ) -> AiCancellable {
        let request = FakeAiRequest()
        calls.append(Call(query: query, config: config, completion: completion, request: request))
        return request
    }

    func complete(_ index: Int, with result: Result<String, KeyrivenAiFailure>) {
        guard calls.indices.contains(index) else { return }
        calls[index].completion(result)
    }
}

final class MockAiURLProtocol: URLProtocol {
    struct CapturedRequest {
        let url: String
        let method: String
        let authorization: String?
        let userAgent: String?
        let opencodeSession: String?
        let body: String
    }

    enum Reply {
        case response(status: Int, headers: [String: String], body: Data)
        case failure(Error)
        case hang
    }

    private static let lock = NSLock()
    private static var handler: ((CapturedRequest) -> Reply)?
    private static var captured: [CapturedRequest] = []
    private static var stopCount = 0

    static func reset(handler: @escaping (CapturedRequest) -> Reply) {
        lock.lock()
        self.handler = handler
        captured = []
        stopCount = 0
        lock.unlock()
    }

    static func requests() -> [CapturedRequest] {
        lock.lock()
        defer { lock.unlock() }
        return captured
    }

    static func stopLoadingCount() -> Int {
        lock.lock()
        defer { lock.unlock() }
        return stopCount
    }

    static func readBody(_ request: URLRequest) -> Data {
        if let body = request.httpBody {
            return body
        }
        guard let stream = request.httpBodyStream else { return Data() }
        stream.open()
        defer { stream.close() }
        var data = Data()
        var buffer = [UInt8](repeating: 0, count: 4096)
        while stream.hasBytesAvailable {
            let count = stream.read(&buffer, maxLength: buffer.count)
            if count <= 0 { break }
            data.append(buffer, count: count)
        }
        return data
    }

    override class func canInit(with request: URLRequest) -> Bool {
        true
    }

    override class func canonicalRequest(for request: URLRequest) -> URLRequest {
        request
    }

    override func startLoading() {
        let captured = CapturedRequest(
            url: request.url?.absoluteString ?? "",
            method: request.httpMethod ?? "",
            authorization: request.value(forHTTPHeaderField: "Authorization"),
            userAgent: request.value(forHTTPHeaderField: "User-Agent"),
            opencodeSession: request.value(forHTTPHeaderField: "x-opencode-session"),
            body: String(decoding: Self.readBody(request), as: UTF8.self)
        )
        Self.lock.lock()
        Self.captured.append(captured)
        let handler = Self.handler
        Self.lock.unlock()
        let reply = handler?(captured) ?? .response(status: 500, headers: [:], body: Data())
        switch reply {
        case .response(let status, let headers, let body):
            guard let url = request.url,
                  let response = HTTPURLResponse(
                      url: url,
                      statusCode: status,
                      httpVersion: "HTTP/1.1",
                      headerFields: headers
                  )
            else {
                client?.urlProtocol(self, didFailWithError: NSError(domain: "MockAiURLProtocol", code: 1))
                return
            }
            client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
            client?.urlProtocol(self, didLoad: body)
            client?.urlProtocolDidFinishLoading(self)
        case .failure(let error):
            client?.urlProtocol(self, didFailWithError: error)
        case .hang:
            break
        }
    }

    override func stopLoading() {
        Self.lock.lock()
        Self.stopCount += 1
        Self.lock.unlock()
    }
}

final class AiTests: XCTestCase {
    private func isolatedDefaults() -> (UserDefaults, String) {
        let suite = "keyriven-ai-tests-\(UUID().uuidString)"
        return (UserDefaults(suiteName: suite)!, suite)
    }

    private func mockConfiguration() -> URLSessionConfiguration {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.protocolClasses = [MockAiURLProtocol.self]
        return configuration
    }

    private func pump(until condition: @escaping () -> Bool, timeout: TimeInterval = 2.0) -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if condition() { return true }
            RunLoop.main.run(until: Date().addingTimeInterval(0.005))
        }
        return condition()
    }

    func testTrackerDropsStaleResultsAndPreservesNewerPending() {
        var tracker = AiRequestTracker()
        let first = tracker.begin()
        XCTAssertTrue(tracker.isPending)
        XCTAssertTrue(tracker.isCurrent(first))
        tracker.invalidate()
        XCTAssertFalse(tracker.isPending)
        XCTAssertFalse(tracker.complete(first))

        let second = tracker.begin()
        XCTAssertNotEqual(first, second)
        XCTAssertFalse(tracker.complete(first))
        XCTAssertTrue(tracker.isPending)
        XCTAssertTrue(tracker.isCurrent(second))
        XCTAssertTrue(tracker.complete(second))
        XCTAssertFalse(tracker.isPending)
        XCTAssertFalse(tracker.complete(second))
    }

    func testSettingsStorePersistsOnlyNonSecretEndpointAndModel() {
        let (defaults, suite) = isolatedDefaults()
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = AiSettingsStore(defaults: defaults)
        XCTAssertEqual(store.load(), AiSettings.defaults)

        store.save(AiSettings(baseURL: "https://example.test/v1", model: "model-x"))
        XCTAssertEqual(store.load().baseURL, "https://example.test/v1")
        XCTAssertEqual(store.load().model, "model-x")
        let raw = String(describing: defaults.dictionaryRepresentation())
        XCTAssertFalse(raw.contains("KeyrivenAiApiKey"))
        XCTAssertFalse(raw.contains("KeyrivenAiKey"))
    }

    func testUrlAndModelValidationRejectUnsafeValues() {
        XCTAssertNil(AiSettings.validateBaseURL("https://api.example.com/v1"))
        XCTAssertNil(AiSettings.validateBaseURL("http://127.0.0.1:1234/v1"))
        XCTAssertNotNil(AiSettings.validateBaseURL("ftp://example.com/v1"))
        XCTAssertNotNil(AiSettings.validateBaseURL("https://user:pass@example.com/v1"))
        XCTAssertNotNil(AiSettings.validateBaseURL("https://example.com/v1?x=1"))
        XCTAssertNotNil(AiSettings.validateBaseURL("https://exa mple.com/v1"))
        XCTAssertNotNil(AiSettings.validateModel(""))
        XCTAssertNil(AiSettings.validateModel("gpt-4o-mini"))
    }

    func testConfigResolverPrefersEnvironmentThenOpenAiThenSecureStore() {
        let settings = AiSettings(baseURL: "https://settings.test/v1", model: "settings-model")
        let secrets = FakeAiSecretStore()
        secrets.stored = "stored-key"
        var environment: [String: String] = [
            "KEYRIVEN_AI_BASE_URL": "https://env.test/v1",
            "KEYRIVEN_AI_MODEL": "env-model",
            "KEYRIVEN_AI_API_KEY": "env-key",
            "OPENAI_API_KEY": "openai-key",
        ]
        let fromKeyriven = AiConfigResolver.resolve(
            settings: settings,
            secretStore: secrets,
            environment: environment
        )
        XCTAssertEqual(fromKeyriven.baseURL, "https://env.test/v1")
        XCTAssertEqual(fromKeyriven.model, "env-model")
        XCTAssertEqual(fromKeyriven.apiKey, "env-key")
        XCTAssertEqual(fromKeyriven.keySource, .keyrivenEnvironment)

        environment.removeValue(forKey: "KEYRIVEN_AI_API_KEY")
        let fromOpenAi = AiConfigResolver.resolve(
            settings: settings,
            secretStore: secrets,
            environment: environment
        )
        XCTAssertEqual(fromOpenAi.apiKey, "openai-key")
        XCTAssertEqual(fromOpenAi.keySource, .openAIEnvironment)

        environment.removeValue(forKey: "OPENAI_API_KEY")
        environment.removeValue(forKey: "KEYRIVEN_AI_BASE_URL")
        environment.removeValue(forKey: "KEYRIVEN_AI_MODEL")
        let fromStore = AiConfigResolver.resolve(
            settings: settings,
            secretStore: secrets,
            environment: environment
        )
        XCTAssertEqual(fromStore.baseURL, "https://settings.test/v1")
        XCTAssertEqual(fromStore.model, "settings-model")
        XCTAssertEqual(fromStore.apiKey, "stored-key")
        XCTAssertEqual(fromStore.keySource, .secureStore)

        secrets.stored = nil
        let missing = AiConfigResolver.resolve(
            settings: settings,
            secretStore: secrets,
            environment: environment
        )
        XCTAssertNil(missing.apiKey)
        XCTAssertEqual(missing.keySource, .missing)
        XCTAssertFalse(AiConfigResolver.missingKeyMessage.contains("stored-key"))
    }

    func testAiClientPostsToConfiguredEndpointAndParsesAnswer() {
        MockAiURLProtocol.reset { _ in
            .response(
                status: 200,
                headers: ["Content-Type": "application/json"],
                body: Data(
                    #"{"choices":[{"message":{"role":"assistant","content":"Mock answer: 4"}}]}"#.utf8
                )
            )
        }
        let client = AiClient(configuration: mockConfiguration())
        let config = AiConfig(
            baseURL: "https://api.example.test/v1/",
            model: "mock-model",
            apiKey: "test-key-do-not-leak",
            keySource: .secureStore
        )
        var outcome: Result<String, KeyrivenAiFailure>?
        let finished = expectation(description: "AI answer")
        client.ask(query: "? what is 2+2?", config: config) { result in
            outcome = result
            finished.fulfill()
        }
        wait(for: [finished], timeout: 3.0)
        guard case .success(let answer) = outcome else {
            XCTFail("expected success, got \(String(describing: outcome))")
            return
        }
        XCTAssertEqual(answer, "Mock answer: 4")
        guard let captured = MockAiURLProtocol.requests().first else {
            XCTFail("expected one captured request")
            return
        }
        XCTAssertEqual(captured.method, "POST")
        XCTAssertEqual(captured.url, "https://api.example.test/v1/chat/completions")
        XCTAssertEqual(captured.authorization, "Bearer test-key-do-not-leak")
        XCTAssertNotEqual(captured.userAgent, "Keyriven/0.1.0")
        XCTAssertNil(captured.opencodeSession)
        XCTAssertTrue(captured.body.contains("mock-model"))
        XCTAssertTrue(captured.body.contains("what is 2+2?"))
    }

    func testAiClientSendsGoHeadersOnlyToOfficialEndpointWithStableOpaqueSession() {
        let goAnswer = Data(
            #"{"choices":[{"message":{"role":"assistant","content":"Go answer"}}]}"#.utf8
        )
        MockAiURLProtocol.reset { _ in
            .response(status: 200, headers: ["Content-Type": "application/json"], body: goAnswer)
        }
        let client = AiClient(configuration: mockConfiguration())
        let goConfig = AiConfig(
            baseURL: "https://opencode.ai/inference/go/openai/v1/",
            model: "deepseek-v4.1-flash",
            apiKey: "test-key-do-not-leak",
            keySource: .secureStore
        )
        let first = expectation(description: "first Go request")
        client.ask(query: "? first", config: goConfig) { result in
            if case .failure(let failure) = result { XCTFail(failure.message) }
            first.fulfill()
        }
        wait(for: [first], timeout: 3.0)
        let second = expectation(description: "second Go request")
        client.ask(query: "? second", config: goConfig) { result in
            if case .failure(let failure) = result { XCTFail(failure.message) }
            second.fulfill()
        }
        wait(for: [second], timeout: 3.0)

        let requests = MockAiURLProtocol.requests()
        XCTAssertEqual(requests.count, 2)
        XCTAssertEqual(
            requests[0].url,
            "https://opencode.ai/inference/go/openai/v1/chat/completions"
        )
        XCTAssertEqual(requests[0].userAgent, "Keyriven/0.1.0")
        let session = requests[0].opencodeSession
        XCTAssertNotNil(session)
        XCTAssertEqual(session?.count, 32)
        XCTAssertTrue(session?.allSatisfy(\.isHexDigit) ?? false)
        XCTAssertEqual(requests[1].opencodeSession, session, "session must be stable")

        let nonGoAnswer = Data(
            #"{"choices":[{"message":{"role":"assistant","content":"Other answer"}}]}"#.utf8
        )
        MockAiURLProtocol.reset { _ in
            .response(status: 200, headers: ["Content-Type": "application/json"], body: nonGoAnswer)
        }
        let nonGoConfig = AiConfig(
            baseURL: "https://api.example.test/v1",
            model: "mock-model",
            apiKey: "test-key-do-not-leak",
            keySource: .secureStore
        )
        let third = expectation(description: "other provider")
        client.ask(query: "? hello", config: nonGoConfig) { result in
            if case .failure(let failure) = result { XCTFail(failure.message) }
            third.fulfill()
        }
        wait(for: [third], timeout: 3.0)
        let other = MockAiURLProtocol.requests().first
        XCTAssertNotNil(other)
        XCTAssertNotEqual(other?.userAgent, "Keyriven/0.1.0")
        XCTAssertNil(other?.opencodeSession)
    }

    func testAiClientHttpFailureDiagnosticsAreSafeBoundedAndDoNotEchoBody() {
        let body = #"{"type":"error","error":{"type":"invalid_request_error","code":"missing_required_parameter","message":"secret question test-key-do-not-leak arbitrary response text"}}"#
        MockAiURLProtocol.reset { _ in
            .response(status: 400, headers: ["Content-Type": "application/json"], body: Data(body.utf8))
        }
        let client = AiClient(configuration: mockConfiguration())
        let config = AiConfig(
            baseURL: "https://opencode.ai/inference/go/openai/v1",
            model: "glm-5.3-flash",
            apiKey: "test-key-do-not-leak",
            keySource: .secureStore
        )
        var outcome: Result<String, KeyrivenAiFailure>?
        let finished = expectation(description: "HTTP 400 diagnostic")
        client.ask(query: "? secret question", config: config) { result in
            outcome = result
            finished.fulfill()
        }
        wait(for: [finished], timeout: 3.0)
        guard case .failure(let failure) = outcome else {
            XCTFail("expected failure")
            return
        }
        XCTAssertTrue(failure.message.contains("HTTP 400"))
        XCTAssertTrue(failure.message.contains("type: invalid_request_error"))
        XCTAssertTrue(failure.message.contains("code: missing_required_parameter"))
        XCTAssertLessThan(failure.message.count, 256)
        XCTAssertFalse(failure.message.contains("test-key-do-not-leak"))
        XCTAssertFalse(failure.message.contains("secret question"))
        XCTAssertFalse(failure.message.contains("arbitrary response text"))

        let stringError = Data(#"{"error":"bad key secret question"}"#.utf8)
        MockAiURLProtocol.reset { _ in
            .response(status: 401, headers: [:], body: stringError)
        }
        let second = expectation(description: "string error")
        client.ask(query: "? secret question", config: config) { result in
            if case .failure(let failure) = result {
                XCTAssertTrue(failure.message.contains("HTTP 401"))
                XCTAssertFalse(failure.message.contains("bad key"))
                XCTAssertFalse(failure.message.contains("secret question"))
            } else {
                XCTFail("expected failure")
            }
            second.fulfill()
        }
        wait(for: [second], timeout: 3.0)

        let huge = Data(repeating: 0x78, count: AiHTTPRequest.maxErrorBodyBytes + 1)
        MockAiURLProtocol.reset { _ in .response(status: 400, headers: [:], body: huge) }
        let third = expectation(description: "oversized error body")
        client.ask(query: "? secret question", config: config) { result in
            if case .failure(let failure) = result {
                XCTAssertTrue(failure.message.contains("HTTP 400"))
                XCTAssertLessThan(failure.message.count, 256)
                XCTAssertFalse(failure.message.contains("xxxx"))
            } else {
                XCTFail("expected failure")
            }
            third.fulfill()
        }
        wait(for: [third], timeout: 3.0)
    }

    func testAiClientErrorsNeverLeakKeyOrQuestion() {
        MockAiURLProtocol.reset { _ in
            .response(status: 401, headers: [:], body: Data("{\"error\":\"bad key\"}".utf8))
        }
        let client = AiClient(configuration: mockConfiguration())
        let config = AiConfig(
            baseURL: "https://api.example.test/v1",
            model: "mock-model",
            apiKey: "test-key-do-not-leak",
            keySource: .secureStore
        )
        var outcome: Result<String, KeyrivenAiFailure>?
        let finished = expectation(description: "HTTP 401")
        client.ask(query: "? secret question", config: config) { result in
            outcome = result
            finished.fulfill()
        }
        wait(for: [finished], timeout: 3.0)
        guard case .failure(let failure) = outcome else {
            XCTFail("expected HTTP failure")
            return
        }
        XCTAssertTrue(failure.message.contains("HTTP 401"))
        XCTAssertFalse(failure.message.contains("test-key-do-not-leak"))
        XCTAssertFalse(failure.message.contains("secret question"))

        MockAiURLProtocol.reset { _ in
            .response(
                status: 200,
                headers: [:],
                body: Data("not json secret-question test-key-do-not-leak".utf8)
            )
        }
        let badClient = AiClient(configuration: mockConfiguration())
        var badOutcome: Result<String, KeyrivenAiFailure>?
        let badFinished = expectation(description: "bad response")
        badClient.ask(query: "? secret question", config: config) { result in
            badOutcome = result
            badFinished.fulfill()
        }
        wait(for: [badFinished], timeout: 3.0)
        guard case .failure(let badFailure) = badOutcome else {
            XCTFail("expected parse failure")
            return
        }
        XCTAssertTrue(badFailure.message.contains("Unexpected AI response"))
        XCTAssertFalse(badFailure.message.contains("test-key-do-not-leak"))
        XCTAssertFalse(badFailure.message.contains("secret question"))
        XCTAssertFalse(badFailure.message.contains("secret-question"))
    }

    func testAiClientMissingKeyFailsOfflineAndDoesNotSend() {
        MockAiURLProtocol.reset { _ in
            .response(status: 200, headers: [:], body: Data())
        }
        let client = AiClient(configuration: mockConfiguration())
        let config = AiConfig(
            baseURL: "https://api.example.test/v1",
            model: "mock-model",
            apiKey: nil,
            keySource: .missing
        )
        var outcome: Result<String, KeyrivenAiFailure>?
        client.ask(query: "? hello", config: config) { outcome = $0 }
        guard case .failure(let failure) = outcome else {
            XCTFail("expected missing key failure")
            return
        }
        XCTAssertTrue(failure.message.contains("No AI API key"))
        XCTAssertTrue(MockAiURLProtocol.requests().isEmpty)
    }

    func testAiClientCancellationSuppressesLateCompletion() {
        MockAiURLProtocol.reset { _ in .hang }
        let client = AiClient(configuration: mockConfiguration())
        let config = AiConfig(
            baseURL: "https://api.example.test/v1",
            model: "mock-model",
            apiKey: "test-key-do-not-leak",
            keySource: .secureStore
        )
        var outcome: Result<String, KeyrivenAiFailure>?
        let request = client.ask(query: "? slow question", config: config) { outcome = $0 }
        XCTAssertTrue(pump(until: { !MockAiURLProtocol.requests().isEmpty }))
        request.cancel()
        RunLoop.main.run(until: Date().addingTimeInterval(0.1))
        XCTAssertNil(outcome)
        XCTAssertGreaterThanOrEqual(MockAiURLProtocol.stopLoadingCount(), 1)
    }

    func testAiClientBlocksRedirectsBoundsResponseAndMapsTimeout() {
        MockAiURLProtocol.reset { _ in
            .response(
                status: 302,
                headers: ["Location": "https://unrelated.example/v1/chat/completions"],
                body: Data()
            )
        }
        let client = AiClient(configuration: mockConfiguration())
        let config = AiConfig(
            baseURL: "https://api.example.test/v1",
            model: "mock-model",
            apiKey: "test-key-do-not-leak",
            keySource: .secureStore
        )
        var redirectOutcome: Result<String, KeyrivenAiFailure>?
        let redirectFinished = expectation(description: "redirect status")
        client.ask(query: "? hi", config: config) { result in
            redirectOutcome = result
            redirectFinished.fulfill()
        }
        wait(for: [redirectFinished], timeout: 3.0)
        guard case .failure(let redirectFailure) = redirectOutcome else {
            XCTFail("expected HTTP 302 failure")
            return
        }
        XCTAssertTrue(redirectFailure.message.contains("HTTP 302"))
        XCTAssertEqual(MockAiURLProtocol.requests().count, 1)
        XCTAssertEqual(
            MockAiURLProtocol.requests().first?.url,
            "https://api.example.test/v1/chat/completions"
        )

        let oversized = Data(repeating: 0x78, count: AiHTTPRequest.maxResponseBytes + 1)
        MockAiURLProtocol.reset { _ in .response(status: 200, headers: [:], body: oversized) }
        let bigClient = AiClient(configuration: mockConfiguration())
        var bigOutcome: Result<String, KeyrivenAiFailure>?
        let bigFinished = expectation(description: "oversized response")
        bigClient.ask(query: "? hi", config: config) { result in
            bigOutcome = result
            bigFinished.fulfill()
        }
        wait(for: [bigFinished], timeout: 5.0)
        guard case .failure(let bigFailure) = bigOutcome else {
            XCTFail("expected oversized failure")
            return
        }
        XCTAssertTrue(bigFailure.message.contains("too large"))

        MockAiURLProtocol.reset { _ in
            .failure(NSError(domain: NSURLErrorDomain, code: NSURLErrorTimedOut))
        }
        let timeoutClient = AiClient(configuration: mockConfiguration())
        var timeoutOutcome: Result<String, KeyrivenAiFailure>?
        let timeoutFinished = expectation(description: "timeout")
        timeoutClient.ask(query: "? hi", config: config) { result in
            timeoutOutcome = result
            timeoutFinished.fulfill()
        }
        wait(for: [timeoutFinished], timeout: 3.0)
        guard case .failure(let timeoutFailure) = timeoutOutcome else {
            XCTFail("expected timeout failure")
            return
        }
        XCTAssertTrue(timeoutFailure.message.contains("timed out"))
    }
}
