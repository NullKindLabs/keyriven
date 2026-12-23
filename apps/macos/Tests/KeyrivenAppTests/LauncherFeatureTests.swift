import AppKit
import KeyrivenBridge
import XCTest
@testable import KeyrivenApp

final class LauncherFeatureTests: XCTestCase {
    final class FakePasteboard: PasteboardReading {
        var changeCount = 0
        var types: [NSPasteboard.PasteboardType]? = [.string]
        var text: String?

        func string(forType type: NSPasteboard.PasteboardType) -> String? {
            type == .string ? text : nil
        }
    }

    final class StubFileSearch: FileSearching {
        func search(_ text: String, completion: @escaping ([String]) -> Void) {}
        func cancel() {}
    }

    override func setUp() {
        super.setUp()
        _ = NSApplication.shared
        _ = NSApp.setActivationPolicy(.accessory)
    }

    func testLauncherTextConfigParsesAliasesAndSnippetEscapes() {
        let (links, linkError) = LauncherTextConfig.parseQuicklinks(
            "GitHub | https://github.com | GH\n# comment\nDocs | https://example.com"
        )
        XCTAssertNil(linkError)
        XCTAssertEqual(links.count, 2)
        XCTAssertEqual(links[0].alias, "gh")
        XCTAssertEqual(links[1].alias, "")
        XCTAssertTrue(LauncherTextConfig.formatQuicklinks(links).contains("GitHub | https://github.com | gh"))

        let (badLinks, badError) = LauncherTextConfig.parseQuicklinks("missing pipe")
        XCTAssertTrue(badLinks.isEmpty)
        XCTAssertNotNil(badError)

        let (snippets, snippetError) = LauncherTextConfig.parseSnippets(
            "sig | Best,\\nPrakhar {date}\n# ignored\nnote | a | b"
        )
        XCTAssertNil(snippetError)
        XCTAssertEqual(snippets.count, 2)
        XCTAssertEqual(snippets[0].text, "Best,\nPrakhar {date}")
        XCTAssertEqual(snippets[1].text, "a | b")
        let round = LauncherTextConfig.parseSnippets(LauncherTextConfig.formatSnippets(snippets))
        XCTAssertNil(round.error)
        XCTAssertEqual(round.items.map(\.text), snippets.map(\.text))
        XCTAssertNotNil(LauncherTextConfig.parseSnippets("no separator").error)
    }

    func testClipboardMonitorSkipsSensitiveAndRespectsOptInAndPause() {
        let pasteboard = FakePasteboard()
        let monitor = ClipboardMonitor(pasteboard: pasteboard)
        var captured: [String] = []
        monitor.onText = { captured.append($0) }

        monitor.poll()
        XCTAssertTrue(captured.isEmpty)

        monitor.configure(enabled: false, paused: false)
        XCTAssertFalse(monitor.isRunning)
        pasteboard.changeCount = 1
        pasteboard.text = "not captured"
        monitor.poll()
        XCTAssertTrue(captured.isEmpty)

        monitor.configure(enabled: true, paused: false)
        XCTAssertTrue(monitor.isRunning)
        pasteboard.changeCount = 2
        pasteboard.text = "local note"
        pasteboard.types = [.string]
        monitor.poll()
        XCTAssertEqual(captured, ["local note"])

        // Platform sensitive/transient/concealed markers are skipped before text.
        pasteboard.changeCount = 3
        pasteboard.text = "hunter2"
        pasteboard.types = [.string, NSPasteboard.PasteboardType("org.nspasteboard.ConcealedType")]
        monitor.poll()
        XCTAssertEqual(captured, ["local note"])
        pasteboard.types = [.string, NSPasteboard.PasteboardType("x-kde-passwordManagerHint")]
        pasteboard.changeCount = 4
        monitor.poll()
        XCTAssertEqual(captured, ["local note"])

        monitor.configure(enabled: true, paused: true)
        XCTAssertFalse(monitor.isRunning)
        pasteboard.changeCount = 5
        pasteboard.text = "while paused"
        pasteboard.types = [.string]
        monitor.poll()
        XCTAssertEqual(captured, ["local note"])

        // Manual capture checks the same sensitive markers and plain text only.
        pasteboard.types = [.string, NSPasteboard.PasteboardType("org.nspasteboard.TransientType")]
        if case .success = ClipboardMonitor.currentText(from: pasteboard) {
            XCTFail("sensitive clipboard must not be captured")
        }
        pasteboard.types = [.string]
        pasteboard.text = "manual note"
        XCTAssertEqual(try? ClipboardMonitor.currentText(from: pasteboard).get(), "manual note")
    }

    func testTabOpensAccessibleContextActionPanelAndEnterRunsDefaultAction() throws {
        XCTAssertTrue(Thread.isMainThread)
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("keyriven-feature-tests-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let core = try KeyrivenCore(usagePath: directory.appendingPathComponent("usage.json").path)
        let prefs = CorePersonalization(snippets: [CoreSnippet(name: "sig", text: "Best regards")])
        _ = try core.setPersonalization(prefs)
        let apps = [
            NativeApp(
                id: "com.example.alpha",
                name: "Alpha",
                subtitle: "Application",
                keywords: ["alpha"],
                iconRef: "/Applications/Alpha.app",
                launchTarget: "/Applications/Alpha.app"
            ),
        ]
        let controller = LauncherController(core: core, apps: apps, fileSearch: StubFileSearch())
        defer {
            controller.shutdown()
            controller.hidePalette()
            controller.paletteWindow.orderOut(nil)
        }
        NSApp.activate(ignoringOtherApps: true)
        controller.showPalette()
        controller.paletteWindow.makeKeyAndOrderFront(nil)
        _ = controller.paletteWindow.makeFirstResponder(controller.searchField)
        let deadline = Date().addingTimeInterval(1.0)
        while Date() < deadline && !(controller.paletteWindow.isVisible && controller.searchField.currentEditor() != nil) {
            RunLoop.main.run(until: Date().addingTimeInterval(0.005))
        }
        let editor = try XCTUnwrap(controller.searchField.currentEditor() as? NSTextView)
        editor.insertText("!sig", replacementRange: NSRange(location: 0, length: 0))
        XCTAssertEqual(controller.currentResultIDs, ["snippet:sig"])
        XCTAssertTrue(controller.footerHintText.contains("Copy result"))
        XCTAssertTrue(controller.footerHintText.contains("Actions"))

        let tab = try XCTUnwrap(NSEvent.keyEvent(
            with: .keyDown,
            location: .zero,
            modifierFlags: [],
            timestamp: ProcessInfo.processInfo.systemUptime,
            windowNumber: controller.paletteWindow.windowNumber,
            context: nil,
            characters: "\t",
            charactersIgnoringModifiers: "\t",
            isARepeat: false,
            keyCode: 48
        ))
        XCTAssertNil(controller.handleLocalKeyDown(tab))
        XCTAssertTrue(controller.isActionPanelVisible)
        XCTAssertEqual(controller.currentContextActions.map(\.kind), ["copy", "preview", "add_favorite"])

        let escape = try XCTUnwrap(NSEvent.keyEvent(
            with: .keyDown,
            location: .zero,
            modifierFlags: [],
            timestamp: ProcessInfo.processInfo.systemUptime,
            windowNumber: controller.paletteWindow.windowNumber,
            context: nil,
            characters: "\u{1b}",
            charactersIgnoringModifiers: "\u{1b}",
            isARepeat: false,
            keyCode: 53
        ))
        XCTAssertNil(controller.handleLocalKeyDown(escape))
        XCTAssertFalse(controller.isActionPanelVisible)
        XCTAssertTrue(controller.isVisible)

        XCTAssertNil(controller.handleLocalKeyDown(tab))
        let enter = try XCTUnwrap(NSEvent.keyEvent(
            with: .keyDown,
            location: .zero,
            modifierFlags: [],
            timestamp: ProcessInfo.processInfo.systemUptime,
            windowNumber: controller.paletteWindow.windowNumber,
            context: nil,
            characters: "\r",
            charactersIgnoringModifiers: "\r",
            isARepeat: false,
            keyCode: 36
        ))
        XCTAssertNil(controller.handleLocalKeyDown(enter))
        XCTAssertFalse(controller.isVisible, "copy action hides the palette")
    }
    func testCommandOpensClipboardModeAndClipboardRowsExposeManagementActions() throws {
        XCTAssertTrue(Thread.isMainThread)
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("keyriven-command-tests-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let core = try KeyrivenCore(usagePath: directory.appendingPathComponent("usage.json").path)
        _ = try core.setPersonalization(CorePersonalization(clipboardEnabled: true))
        let now = UInt64(Date().timeIntervalSince1970)
        let recorded = core.clipboardRecord(text: "clipboard management note", source: "macos", now: now)
        XCTAssertTrue(recorded.recorded)
        let controller = LauncherController(core: core, apps: [], fileSearch: StubFileSearch())
        defer {
            controller.shutdown()
            controller.hidePalette()
            controller.paletteWindow.orderOut(nil)
        }
        NSApp.activate(ignoringOtherApps: true)
        controller.showPalette()
        controller.paletteWindow.makeKeyAndOrderFront(nil)
        _ = controller.paletteWindow.makeFirstResponder(controller.searchField)
        let deadline = Date().addingTimeInterval(1.0)
        while Date() < deadline && !(controller.paletteWindow.isVisible && controller.searchField.currentEditor() != nil) {
            RunLoop.main.run(until: Date().addingTimeInterval(0.005))
        }
        let editor = try XCTUnwrap(controller.searchField.currentEditor() as? NSTextView)
        editor.insertText("cb", replacementRange: NSRange(location: 0, length: 0))
        XCTAssertEqual(controller.currentResultIDs.first, "command:clipboard-history")
        XCTAssertTrue(controller.footerHintText.contains("Open command"))

        let enter = try XCTUnwrap(NSEvent.keyEvent(
            with: .keyDown,
            location: .zero,
            modifierFlags: [],
            timestamp: ProcessInfo.processInfo.systemUptime,
            windowNumber: controller.paletteWindow.windowNumber,
            context: nil,
            characters: "\r",
            charactersIgnoringModifiers: "\r",
            isARepeat: false,
            keyCode: 36
        ))
        XCTAssertNil(controller.handleLocalKeyDown(enter))
        XCTAssertEqual(controller.searchField.stringValue, "~")
        let clipID = try XCTUnwrap(recorded.id)
        XCTAssertEqual(controller.currentResultIDs.first, "clipboard:\(clipID)")

        let tab = try XCTUnwrap(NSEvent.keyEvent(
            with: .keyDown,
            location: .zero,
            modifierFlags: [],
            timestamp: ProcessInfo.processInfo.systemUptime,
            windowNumber: controller.paletteWindow.windowNumber,
            context: nil,
            characters: "\t",
            charactersIgnoringModifiers: "\t",
            isARepeat: false,
            keyCode: 48
        ))
        XCTAssertNil(controller.handleLocalKeyDown(tab))
        XCTAssertTrue(controller.isActionPanelVisible)
        XCTAssertEqual(
            controller.currentContextActions.map(\.kind),
            ["copy", "preview", "pin_clipboard", "delete_clipboard", "clear_clipboard"]
        )
    }

}
