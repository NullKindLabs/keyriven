import AppKit
import KeyrivenBridge
import XCTest
@testable import KeyrivenApp

final class AiControllerTests: XCTestCase {
    final class StubFileSearch: FileSearching {
        func search(_ text: String, completion: @escaping ([String]) -> Void) {}
        func cancel() {}
    }

    override func setUp() {
        super.setUp()
        _ = NSApplication.shared
        _ = NSApp.setActivationPolicy(.accessory)
    }

    private func temporaryDirectory() throws -> URL {
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("keyriven-ai-controller-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        return directory
    }

    private func defaultApps() -> [NativeApp] {
        [
            NativeApp(
                id: "com.example.alpha",
                name: "Alpha",
                subtitle: "Application",
                keywords: ["alpha"],
                iconRef: "/Applications/Alpha.app",
                launchTarget: "/Applications/Alpha.app"
            ),
        ]
    }

    private func makeController(
        temp: URL,
        requester: FakeAiRequester,
        secrets: FakeAiSecretStore,
        defaults: UserDefaults,
        environment: [String: String]
    ) throws -> LauncherController {
        let core = try KeyrivenCore(usagePath: temp.appendingPathComponent("usage.json").path)
        return LauncherController(
            core: core,
            apps: defaultApps(),
            fileSearch: StubFileSearch(),
            aiClient: requester,
            aiSecrets: secrets,
            aiSettings: AiSettingsStore(defaults: defaults),
            aiEnvironment: { environment }
        )
    }

    private func showPalette(_ controller: LauncherController) {
        NSApp.activate(ignoringOtherApps: true)
        controller.showPalette()
        controller.paletteWindow.makeKeyAndOrderFront(nil)
        _ = controller.paletteWindow.makeFirstResponder(controller.searchField)
        let deadline = Date().addingTimeInterval(1.0)
        while Date() < deadline && !(controller.paletteWindow.isVisible && controller.searchField.currentEditor() != nil) {
            RunLoop.main.run(until: Date().addingTimeInterval(0.005))
        }
    }

    private func setQuery(_ controller: LauncherController, _ text: String) {
        controller.searchField.stringValue = text
        controller.controlTextDidChange(
            Notification(name: Notification.Name("KeyrivenTestQueryChanged"), object: controller.searchField)
        )
    }

    private func keyEvent(_ keyCode: UInt16, _ characters: String, window: NSWindow) throws -> NSEvent {
        try XCTUnwrap(NSEvent.keyEvent(
            with: .keyDown,
            location: .zero,
            modifierFlags: [],
            timestamp: ProcessInfo.processInfo.systemUptime,
            windowNumber: window.windowNumber,
            context: nil,
            characters: characters,
            charactersIgnoringModifiers: characters,
            isARepeat: false,
            keyCode: keyCode
        ))
    }

    private func configuredSecrets(_ defaults: UserDefaults) -> FakeAiSecretStore {
        let secrets = FakeAiSecretStore()
        secrets.stored = "stored-key"
        let store = AiSettingsStore(defaults: defaults)
        store.save(AiSettings(baseURL: "https://settings.test/v1", model: "settings-model"))
        return secrets
    }

    func testQuestionTypingShowsAskAiWithoutSendingAndEnterSubmits() throws {
        XCTAssertTrue(Thread.isMainThread)
        let temp = try temporaryDirectory()
        let suite = "keyriven-ai-controller-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defer {
            defaults.removePersistentDomain(forName: suite)
            try? FileManager.default.removeItem(at: temp)
        }
        let requester = FakeAiRequester()
        let secrets = configuredSecrets(defaults)
        let controller = try makeController(
            temp: temp,
            requester: requester,
            secrets: secrets,
            defaults: defaults,
            environment: [:]
        )
        defer {
            controller.shutdown()
            controller.hidePalette()
            controller.paletteWindow.orderOut(nil)
        }
        showPalette(controller)
        setQuery(controller, "? what is 2+2")
        XCTAssertEqual(controller.currentResultIDs, ["ai:submit"])
        XCTAssertEqual(controller.currentResults.first?.title, "Ask AI")
        XCTAssertEqual(controller.currentResults.first?.resultAction, CoreAction.askAi)
        XCTAssertEqual(controller.currentResults.first?.value, "what is 2+2")
        XCTAssertTrue(controller.footerHintText.contains("Ask AI"))
        XCTAssertTrue(requester.calls.isEmpty, "typing must never send a request")
        RunLoop.main.run(until: Date().addingTimeInterval(0.05))
        XCTAssertTrue(requester.calls.isEmpty, "typing must never send a request")

        let enter = try keyEvent(36, "\r", window: controller.paletteWindow)
        XCTAssertNil(controller.handleLocalKeyDown(enter))
        XCTAssertEqual(requester.calls.count, 1)
        XCTAssertEqual(requester.calls[0].query, "? what is 2+2")
        XCTAssertEqual(requester.calls[0].config.apiKey, "stored-key")
        XCTAssertEqual(requester.calls[0].config.baseURL, "https://settings.test/v1")
        XCTAssertTrue(controller.isAiPendingForTesting)
        XCTAssertEqual(controller.currentResults.first?.title, "Asking AI provider…")
        XCTAssertFalse(controller.currentResults.first?.actionable ?? true)

        requester.complete(0, with: .success("Mock answer: 4"))
        XCTAssertFalse(controller.isAiPendingForTesting)
        XCTAssertEqual(controller.currentResultIDs, ["ai:answer"])
        let answer = try XCTUnwrap(controller.currentResults.first)
        XCTAssertEqual(answer.title, "AI answer")
        XCTAssertEqual(answer.value, "Mock answer: 4")
        XCTAssertEqual(answer.resultAction, .copy)
        XCTAssertTrue(controller.footerHintText.contains("Copy result"))
    }

    func testQueryChangeCancelsAndStaleResultsNeverReplaceNewerPending() throws {
        XCTAssertTrue(Thread.isMainThread)
        let temp = try temporaryDirectory()
        let suite = "keyriven-ai-controller-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defer {
            defaults.removePersistentDomain(forName: suite)
            try? FileManager.default.removeItem(at: temp)
        }
        let requester = FakeAiRequester()
        let secrets = configuredSecrets(defaults)
        let controller = try makeController(
            temp: temp,
            requester: requester,
            secrets: secrets,
            defaults: defaults,
            environment: [:]
        )
        defer {
            controller.shutdown()
            controller.hidePalette()
            controller.paletteWindow.orderOut(nil)
        }
        showPalette(controller)
        setQuery(controller, "? first question")
        let enter = try keyEvent(36, "\r", window: controller.paletteWindow)
        XCTAssertNil(controller.handleLocalKeyDown(enter))
        XCTAssertEqual(requester.calls.count, 1)

        setQuery(controller, "? second question")
        XCTAssertEqual(requester.calls[0].request.cancelCount, 1)
        XCTAssertFalse(controller.isAiPendingForTesting)
        XCTAssertEqual(controller.currentResultIDs, ["ai:submit"])

        // Late answer/error from the first question must be dropped entirely.
        requester.complete(0, with: .success("stale answer"))
        XCTAssertEqual(controller.currentResultIDs, ["ai:submit"])
        XCTAssertNotEqual(controller.currentResults.first?.title, "AI answer")

        XCTAssertNil(controller.handleLocalKeyDown(enter))
        XCTAssertEqual(requester.calls.count, 2)
        XCTAssertTrue(controller.isAiPendingForTesting)
        requester.complete(0, with: .failure(KeyrivenAiFailure("late error")))
        XCTAssertTrue(controller.isAiPendingForTesting)
        XCTAssertEqual(controller.currentResults.first?.title, "Asking AI provider…")

        requester.complete(1, with: .success("fresh answer"))
        XCTAssertFalse(controller.isAiPendingForTesting)
        XCTAssertEqual(controller.currentResults.first?.title, "AI answer")
        XCTAssertEqual(controller.currentResults.first?.value, "fresh answer")
    }

    func testHideCancelsAndDropsLateResult() throws {
        XCTAssertTrue(Thread.isMainThread)
        let temp = try temporaryDirectory()
        let suite = "keyriven-ai-controller-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defer {
            defaults.removePersistentDomain(forName: suite)
            try? FileManager.default.removeItem(at: temp)
        }
        let requester = FakeAiRequester()
        let secrets = configuredSecrets(defaults)
        let controller = try makeController(
            temp: temp,
            requester: requester,
            secrets: secrets,
            defaults: defaults,
            environment: [:]
        )
        defer {
            controller.shutdown()
            controller.hidePalette()
            controller.paletteWindow.orderOut(nil)
        }
        showPalette(controller)
        setQuery(controller, "? slow question")
        let enter = try keyEvent(36, "\r", window: controller.paletteWindow)
        XCTAssertNil(controller.handleLocalKeyDown(enter))
        let request = requester.calls[0].request
        let escape = try keyEvent(53, "\u{1b}", window: controller.paletteWindow)
        XCTAssertNil(controller.handleLocalKeyDown(escape))
        XCTAssertFalse(controller.isVisible)
        XCTAssertEqual(request.cancelCount, 1)
        XCTAssertTrue(controller.currentResultIDs.isEmpty)

        requester.complete(0, with: .success("late answer"))
        XCTAssertTrue(controller.currentResultIDs.isEmpty)
    }

    func testMissingKeyBareQuestionAndErrorAreReadableAndOffline() throws {
        XCTAssertTrue(Thread.isMainThread)
        let temp = try temporaryDirectory()
        let suite = "keyriven-ai-controller-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defer {
            defaults.removePersistentDomain(forName: suite)
            try? FileManager.default.removeItem(at: temp)
        }
        let requester = FakeAiRequester()
        let secrets = FakeAiSecretStore()
        let controller = try makeController(
            temp: temp,
            requester: requester,
            secrets: secrets,
            defaults: defaults,
            environment: [:]
        )
        defer {
            controller.shutdown()
            controller.hidePalette()
            controller.paletteWindow.orderOut(nil)
        }
        showPalette(controller)
        setQuery(controller, "?")
        XCTAssertEqual(controller.currentResults.first?.resultKind, CoreResultKind.hint)
        XCTAssertFalse(controller.currentResults.first?.actionable ?? true)
        XCTAssertTrue(controller.currentResults.first?.title.contains("Type a question") ?? false)
        let enter = try keyEvent(36, "\r", window: controller.paletteWindow)
        XCTAssertNil(controller.handleLocalKeyDown(enter))
        XCTAssertTrue(requester.calls.isEmpty)

        setQuery(controller, "? secret question")
        XCTAssertEqual(controller.currentResultIDs, ["ai:submit"])
        XCTAssertNil(controller.handleLocalKeyDown(enter))
        XCTAssertTrue(requester.calls.isEmpty, "missing key must fail before network")
        let failure = try XCTUnwrap(controller.currentResults.first)
        XCTAssertEqual(failure.title, "AI request failed")
        XCTAssertTrue(failure.subtitle.contains("No AI API key"))
        XCTAssertFalse(failure.subtitle.contains("secret question"))
        XCTAssertFalse(failure.actionable)

        // With a key, a provider error is readable and never echoes the key.
        secrets.stored = "test-key-do-not-leak"
        setQuery(controller, "? another question")
        XCTAssertNil(controller.handleLocalKeyDown(enter))
        XCTAssertEqual(requester.calls.count, 1)
        requester.complete(
            0,
            with: .failure(KeyrivenAiFailure(
                "AI provider returned HTTP 401 — check base URL, model and key"
            ))
        )
        let errorRow = try XCTUnwrap(controller.currentResults.first)
        XCTAssertEqual(errorRow.title, "AI request failed")
        XCTAssertTrue(errorRow.subtitle.contains("HTTP 401"))
        XCTAssertFalse(errorRow.subtitle.contains("test-key-do-not-leak"))
        XCTAssertFalse(errorRow.subtitle.contains("another question"))
    }
}
