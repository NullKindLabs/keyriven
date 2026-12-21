import AppKit
import KeyrivenBridge
import XCTest
@testable import KeyrivenApp

final class LauncherControllerTests: XCTestCase {
    final class FakeFileSearch: FileSearching {
        struct Request {
            let text: String
            let completion: ([String]) -> Void
        }

        private(set) var requests: [Request] = []
        private(set) var cancelCount = 0

        func search(_ text: String, completion: @escaping ([String]) -> Void) {
            requests.append(Request(text: text, completion: completion))
        }

        func cancel() {
            cancelCount += 1
        }

        func complete(_ index: Int, with paths: [String]) {
            guard requests.indices.contains(index) else { return }
            requests[index].completion(paths)
        }
    }

    override func setUp() {
        super.setUp()
        _ = NSApplication.shared
        _ = NSApp.setActivationPolicy(.accessory)
    }

    private func temporaryDirectory() throws -> URL {
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("keyriven-appkit-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        return directory
    }

    private func makeFile(_ name: String, in directory: URL) throws -> String {
        let documents = directory.appendingPathComponent("Documents", isDirectory: true)
        try FileManager.default.createDirectory(at: documents, withIntermediateDirectories: true)
        let url = documents.appendingPathComponent(name)
        try Data("fixture".utf8).write(to: url)
        return url.path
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
            NativeApp(
                id: "com.example.beta",
                name: "Beta",
                subtitle: "Application",
                keywords: ["beta"],
                iconRef: "/Applications/Beta.app",
                launchTarget: "/Applications/Beta.app"
            ),
            NativeApp(
                id: "com.example.calculator",
                name: "Calculator",
                subtitle: "Application",
                keywords: ["math"],
                iconRef: "/System/Applications/Calculator.app",
                launchTarget: "/System/Applications/Calculator.app"
            ),
        ]
    }

    private func makeController(
        fake: FakeFileSearch,
        temp: URL,
        apps: [NativeApp]? = nil
    ) throws -> LauncherController {
        let core = try KeyrivenCore(usagePath: temp.appendingPathComponent("usage.json").path)
        return LauncherController(core: core, apps: apps ?? defaultApps(), fileSearch: fake)
    }

    @discardableResult
    private func pump(until condition: @escaping () -> Bool, timeout: TimeInterval = 2.0) -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if condition() { return true }
            RunLoop.main.run(until: Date().addingTimeInterval(0.005))
        }
        return condition()
    }

    private func showPalette(_ controller: LauncherController) {
        NSApp.activate(ignoringOtherApps: true)
        controller.showPalette()
        controller.paletteWindow.makeKeyAndOrderFront(nil)
        _ = controller.paletteWindow.makeFirstResponder(controller.searchField)
        _ = pump(until: { controller.paletteWindow.isVisible && controller.searchField.currentEditor() != nil }, timeout: 1.0)
    }

    private func fieldEditor(_ controller: LauncherController) throws -> NSTextView {
        if controller.searchField.currentEditor() == nil {
            controller.paletteWindow.makeKey()
            _ = controller.paletteWindow.makeFirstResponder(controller.searchField)
            _ = pump(until: { controller.searchField.currentEditor() != nil }, timeout: 1.0)
        }
        return try XCTUnwrap(controller.searchField.currentEditor() as? NSTextView)
    }

    private func insert(_ text: String, into controller: LauncherController) throws {
        let editor = try fieldEditor(controller)
        let length = (editor.string as NSString).length
        editor.setSelectedRange(NSRange(location: length, length: 0))
        editor.insertText(text, replacementRange: NSRange(location: length, length: 0))
    }

    private func deleteBackward(in controller: LauncherController) throws {
        let editor = try fieldEditor(controller)
        let length = (editor.string as NSString).length
        editor.setSelectedRange(NSRange(location: length, length: 0))
        editor.deleteBackward(nil)
    }

    private func keyEvent(_ keyCode: UInt16, characters: String, window: NSWindow) throws -> NSEvent {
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

    func testRapidTypingSearchCancelBackspaceAndCloseWithAsyncResults() throws {
        XCTAssertTrue(Thread.isMainThread)
        let temp = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: temp) }
        let fake = FakeFileSearch()
        let controller = try makeController(fake: fake, temp: temp)
        defer {
            controller.shutdown()
            controller.hidePalette()
            controller.paletteWindow.orderOut(nil)
        }
        showPalette(controller)
        XCTAssertTrue(controller.isVisible)
        XCTAssertNotNil(try fieldEditor(controller))

        // One character stays local without starting Spotlight.
        try insert("q", into: controller)
        XCTAssertTrue(pump(until: { controller.searchField.stringValue == "q" }))
        RunLoop.main.run(until: Date().addingTimeInterval(0.18))
        XCTAssertTrue(fake.requests.isEmpty, "single-character queries must not start file search")

        // Two characters start the debounced real controller path.
        try insert("z", into: controller)
        XCTAssertTrue(pump(until: { controller.searchField.stringValue == "qz" }))
        XCTAssertTrue(pump(until: { fake.requests.count == 1 }, timeout: 1.0))
        XCTAssertEqual(fake.requests[0].text, "qz")

        // Continue typing; the stale async result must be discarded.
        let staleReport = try makeFile("stale-report.pdf", in: temp)
        try insert("x", into: controller)
        XCTAssertTrue(pump(until: { controller.searchField.stringValue == "qzx" }))
        fake.complete(0, with: [staleReport])
        XCTAssertFalse(controller.currentResultIDs.contains("file:\(staleReport)"))

        XCTAssertTrue(pump(until: { fake.requests.count == 2 }, timeout: 1.0))
        XCTAssertEqual(fake.requests[1].text, "qzx")
        let currentReport = try makeFile("qzx-report.pdf", in: temp)
        let secondFile = try makeFile("qzx-notes.txt", in: temp)
        fake.complete(1, with: [currentReport, secondFile])
        XCTAssertTrue(pump(until: { controller.currentResultIDs.contains("file:\(currentReport)") }, timeout: 1.0))
        XCTAssertEqual(controller.currentResultIDs.count, 2)
        XCTAssertTrue(controller.currentResultIDs.indices.contains(controller.selectedIndexForTesting))
        XCTAssertNotNil(controller.selectedResultID)
        XCTAssertGreaterThanOrEqual(fake.cancelCount, 1)

        // Selection navigation stays inside bounds and wraps.
        let down = try keyEvent(125, characters: "\u{f701}", window: controller.paletteWindow)
        let up = try keyEvent(126, characters: "\u{f700}", window: controller.paletteWindow)
        XCTAssertNil(controller.handleLocalKeyDown(down))
        XCTAssertEqual(controller.selectedIndexForTesting, 1)
        XCTAssertNil(controller.handleLocalKeyDown(down))
        XCTAssertEqual(controller.selectedIndexForTesting, 0)
        XCTAssertNil(controller.handleLocalKeyDown(up))
        XCTAssertEqual(controller.selectedIndexForTesting, 1)
        XCTAssertNil(controller.handleLocalKeyDown(up))
        XCTAssertEqual(controller.selectedIndexForTesting, 0)

        // Backspace replaces results with a smaller async set; stale selection
        // is recomputed to a valid actionable row instead of indexing out of bounds.
        try deleteBackward(in: controller)
        XCTAssertTrue(pump(until: { controller.searchField.stringValue == "qz" }))
        XCTAssertTrue(pump(until: { fake.requests.count == 3 }, timeout: 1.0))
        XCTAssertEqual(fake.requests[2].text, "qz")
        let replacement = try makeFile("qz-final.pdf", in: temp)
        fake.complete(2, with: [replacement])
        XCTAssertTrue(pump(until: { controller.currentResultIDs.contains("file:\(replacement)") }, timeout: 1.0))
        XCTAssertTrue(controller.currentResultIDs.indices.contains(controller.selectedIndexForTesting))
        let selectedID = try XCTUnwrap(controller.selectedResultID)
        XCTAssertTrue(controller.currentResultIDs.contains(selectedID))

        // Escape closes, clears, and ignores late async results.
        let escape = try keyEvent(53, characters: "\u{1b}", window: controller.paletteWindow)
        let cancelsBeforeClose = fake.cancelCount
        XCTAssertNil(controller.handleLocalKeyDown(escape))
        XCTAssertFalse(controller.isVisible)
        XCTAssertEqual(controller.searchField.stringValue, "")
        XCTAssertTrue(controller.currentResultIDs.isEmpty)
        XCTAssertEqual(controller.selectedIndexForTesting, 0)
        XCTAssertGreaterThan(fake.cancelCount, cancelsBeforeClose)
        fake.complete(2, with: [replacement])
        XCTAssertTrue(controller.currentResultIDs.isEmpty)
    }

    func testSearchingKeyReturnOpensMonitorViaRustResultAndCallback() throws {
        XCTAssertTrue(Thread.isMainThread)
        let temp = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: temp) }
        let controller = try makeController(fake: FakeFileSearch(), temp: temp)
        defer {
            controller.shutdown()
            controller.hidePalette()
            controller.paletteWindow.orderOut(nil)
        }
        var monitorOpenCount = 0
        var openedPaths: [String] = []
        controller.onOpenMonitor = { monitorOpenCount += 1 }
        controller.openPath = { path in
            openedPaths.append(path)
            return true
        }
        showPalette(controller)
        try insert("key", into: controller)
        XCTAssertTrue(pump(until: {
            controller.selectedResultID == NativeApp.monitorCommandResultID
        }))
        let result = try XCTUnwrap(controller.currentResults.first)
        XCTAssertEqual(result.id, NativeApp.monitorCommandResultID)
        XCTAssertEqual(result.value, NativeApp.monitorCommandID)
        XCTAssertEqual(result.title, "Keyriven Monitor")
        XCTAssertTrue(controller.footerHintText.contains("Open monitor"))

        let returnKey = try keyEvent(36, characters: "\r", window: controller.paletteWindow)
        XCTAssertNil(controller.handleLocalKeyDown(returnKey))
        XCTAssertEqual(monitorOpenCount, 1)
        XCTAssertTrue(openedPaths.isEmpty, "Monitor command must not fall through to opening a path")
        XCTAssertFalse(controller.isVisible)
        XCTAssertEqual(controller.searchField.stringValue, "")
        XCTAssertTrue(controller.currentResultIDs.isEmpty)
    }

    func testEmptyLauncherShowsMonitorSecondBeforeCatalogAndClickOpensDashboard() throws {
        XCTAssertTrue(Thread.isMainThread)
        let temp = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: temp) }
        let controller = try makeController(fake: FakeFileSearch(), temp: temp, apps: [])
        defer {
            controller.shutdown()
            controller.hidePalette()
            controller.paletteWindow.orderOut(nil)
        }
        var monitorOpenCount = 0
        var openedPaths: [String] = []
        controller.onOpenMonitor = { monitorOpenCount += 1 }
        controller.openPath = { path in
            openedPaths.append(path)
            return true
        }
        showPalette(controller)
        XCTAssertEqual(controller.currentResults.map(\.title), ["Applications", "Keyriven Monitor"])
        XCTAssertEqual(controller.currentResultIDs[0], NativeApp.applicationsCommandResultID)
        XCTAssertEqual(controller.currentResultIDs[1], NativeApp.monitorCommandResultID)
        XCTAssertEqual(controller.currentResults.filter(\.isMonitorCommand).count, 1)
        XCTAssertTrue(controller.currentResults.allSatisfy(\.actionable))

        // Catalog arrival replaces only the fallback while keeping Monitor second.
        controller.setApps(defaultApps())
        XCTAssertEqual(controller.currentResults.count, 4)
        XCTAssertEqual(controller.currentResults[0].title, "Alpha")
        XCTAssertEqual(controller.currentResultIDs[1], NativeApp.monitorCommandResultID)
        XCTAssertEqual(controller.currentResults.filter(\.isMonitorCommand).count, 1)
        XCTAssertFalse(controller.currentResultIDs.contains(NativeApp.applicationsCommandResultID))

        let monitorRow = try XCTUnwrap(controller.resultRowsForTesting.first { row in
            row.result?.isMonitorCommand == true
        })
        let mouseUp = try XCTUnwrap(NSEvent.mouseEvent(
            with: .leftMouseUp,
            location: .zero,
            modifierFlags: [],
            timestamp: ProcessInfo.processInfo.systemUptime,
            windowNumber: controller.paletteWindow.windowNumber,
            context: nil,
            eventNumber: 0,
            clickCount: 1,
            pressure: 0
        ))
        monitorRow.mouseUp(with: mouseUp)
        XCTAssertEqual(monitorOpenCount, 1)
        XCTAssertTrue(openedPaths.isEmpty)
        XCTAssertFalse(controller.isVisible)
    }

    func testTypingRestoresNormalRankingWithoutPinningAndClearingRestoresMonitorSecond() throws {
        XCTAssertTrue(Thread.isMainThread)
        let temp = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: temp) }
        let controller = try makeController(fake: FakeFileSearch(), temp: temp)
        defer {
            controller.shutdown()
            controller.hidePalette()
            controller.paletteWindow.orderOut(nil)
        }
        showPalette(controller)
        XCTAssertEqual(controller.currentResults[0].title, "Alpha")
        XCTAssertEqual(controller.currentResults[1].title, "Keyriven Monitor")
        XCTAssertEqual(controller.currentResults.filter(\.isMonitorCommand).count, 1)

        // Typed query uses ordinary Rust ranking: Monitor matches "key" at row 0.
        try insert("key", into: controller)
        XCTAssertTrue(pump(until: { controller.currentResultIDs.first == NativeApp.monitorCommandResultID }))
        XCTAssertEqual(controller.currentResultIDs, [NativeApp.monitorCommandResultID])
        XCTAssertEqual(controller.selectedIndexForTesting, 0)

        try deleteBackward(in: controller)
        try deleteBackward(in: controller)
        try deleteBackward(in: controller)
        XCTAssertTrue(pump(until: { controller.searchField.stringValue.isEmpty }))
        XCTAssertTrue(pump(until: {
            controller.currentResults.count >= 2
                && controller.currentResults[1].isMonitorCommand
        }))
        XCTAssertEqual(controller.currentResults[0].title, "Alpha")
        XCTAssertEqual(controller.currentResults[1].title, "Keyriven Monitor")
        XCTAssertEqual(controller.currentResults.filter(\.isMonitorCommand).count, 1)
    }

    func testOrdinaryAppLaunchIsPreservedAndNotInterceptedAsMonitor() throws {
        XCTAssertTrue(Thread.isMainThread)
        let temp = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: temp) }
        let controller = try makeController(fake: FakeFileSearch(), temp: temp)
        defer {
            controller.shutdown()
            controller.hidePalette()
            controller.paletteWindow.orderOut(nil)
        }
        var monitorOpenCount = 0
        var openedPaths: [String] = []
        controller.onOpenMonitor = { monitorOpenCount += 1 }
        controller.openPath = { path in
            openedPaths.append(path)
            return true
        }
        showPalette(controller)
        try insert("alpha", into: controller)
        XCTAssertTrue(pump(until: { controller.selectedResultID == "app:com.example.alpha" }))
        XCTAssertTrue(controller.footerHintText.contains("Open app"))
        let returnKey = try keyEvent(36, characters: "\r", window: controller.paletteWindow)
        XCTAssertNil(controller.handleLocalKeyDown(returnKey))
        XCTAssertEqual(openedPaths, ["/Applications/Alpha.app"])
        XCTAssertEqual(monitorOpenCount, 0)
        XCTAssertFalse(controller.isVisible)
    }

    func testRepeatedToggleAndFocusRetainsSinglePalette() throws {
        XCTAssertTrue(Thread.isMainThread)
        let temp = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: temp) }
        let controller = try makeController(fake: FakeFileSearch(), temp: temp)
        defer {
            controller.shutdown()
            controller.hidePalette()
            controller.paletteWindow.orderOut(nil)
        }
        showPalette(controller)
        XCTAssertTrue(controller.isVisible)
        XCTAssertTrue(pump(until: {
            let editor = controller.searchField.currentEditor()
            return editor != nil && controller.paletteWindow.firstResponder === editor
        }, timeout: 1.0))

        try insert("al", into: controller)
        XCTAssertTrue(pump(until: { controller.searchField.stringValue == "al" }))

        // Showing an already visible palette focuses it without clearing input.
        controller.showPalette()
        XCTAssertTrue(controller.isVisible)
        XCTAssertEqual(controller.searchField.stringValue, "al")
        XCTAssertTrue(pump(until: {
            let editor = controller.searchField.currentEditor()
            return editor != nil && controller.paletteWindow.firstResponder === editor
        }, timeout: 1.0))

        for _ in 0..<10 {
            controller.toggle()
            XCTAssertFalse(controller.isVisible)
            XCTAssertEqual(controller.searchField.stringValue, "")
            controller.toggle()
            XCTAssertTrue(controller.isVisible)
            XCTAssertTrue(pump(until: {
                let editor = controller.searchField.currentEditor()
                return editor != nil && controller.paletteWindow.firstResponder === editor
            }, timeout: 0.5))
        }
        controller.toggle()
        XCTAssertFalse(controller.isVisible)
        controller.showPalette()
        XCTAssertTrue(controller.isVisible)
        XCTAssertTrue(pump(until: {
            let editor = controller.searchField.currentEditor()
            return editor != nil && controller.paletteWindow.firstResponder === editor
        }, timeout: 1.0))
    }
}
