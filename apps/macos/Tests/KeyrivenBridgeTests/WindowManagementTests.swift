import KeyrivenBridge
import XCTest

final class WindowManagementTests: XCTestCase {
    func testWindowManagementBridgeRoundtripAndTitlePrivacy() throws {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("keyriven-wm-bridge-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let usageURL = dir.appendingPathComponent("usage.json")
        let core = try KeyrivenCore(usagePath: usageURL.path)

        let caps = try core.wmSetCapabilities(platform: "macos", accessibilityGranted: true)
        XCTAssertEqual(caps.platform, "macos")
        XCTAssertEqual(caps.operations.first { $0.op == "move_resize" }?.status, "supported")
        XCTAssertEqual(caps.operations.first { $0.op == "icons" }?.status, "supported")
        XCTAssertEqual(caps.operations.first { $0.op == "overlay_hud" }?.status, "supported")
        XCTAssertEqual(caps.operations.first { $0.op == "thumbnails" }?.status, "permission_required")
        XCTAssertEqual(caps.operations.first { $0.op == "workspaces" }?.status, "unsupported")

        var (settings, defaults, _) = try core.wmSettingsGet(platform: "macos")
        XCTAssertFalse(settings.enabled)
        XCTAssertEqual(defaults.shortcuts["switcher_next"], "option+tab")
        XCTAssertEqual(defaults.shortcuts["switcher_prev"], "option+shift+tab")
        XCTAssertEqual(defaults.advancedSwitcher?.layout, "grid")
        XCTAssertEqual(defaults.advancedSwitcher?.showPreviews, true)
        XCTAssertEqual(defaults.advancedSwitcher?.showDisplayBadges, true)
        XCTAssertEqual(defaults.advancedSwitcher?.showDelayMs, 80)
        settings.enabled = true
        _ = try core.wmSettingsSet(settings)

        let snap = CoreWindowSnapshot(
            windows: [
                CoreWindowInfo(
                    id: "w1",
                    pid: 10,
                    appName: "Safari",
                    title: "Local Secret Tab",
                    frame: CoreRect(x: 100, y: 60, width: 800, height: 600),
                    monitorId: "m1",
                    active: true
                ),
                CoreWindowInfo(
                    id: "w2",
                    pid: 20,
                    appName: "Notes",
                    title: "Checklist",
                    frame: CoreRect(x: -1500, y: 40, width: 700, height: 500),
                    monitorId: "m2",
                    active: false
                ),
                CoreWindowInfo(
                    id: "self",
                    pid: 99,
                    appName: "Keyriven",
                    title: "Keyriven",
                    monitorId: "m1",
                    isSelf: true
                ),
            ],
            monitors: [
                CoreMonitorInfo(
                    id: "m1",
                    name: "Main",
                    frame: CoreRect(x: 0, y: 0, width: 1440, height: 900),
                    workArea: CoreRect(x: 0, y: 24, width: 1440, height: 876),
                    scaleFactor: 2.0,
                    primary: true
                ),
                CoreMonitorInfo(
                    id: "m2",
                    name: "External",
                    frame: CoreRect(x: -1920, y: 0, width: 1920, height: 1080),
                    workArea: CoreRect(x: -1920, y: 24, width: 1920, height: 1056),
                    scaleFactor: 1.0,
                    primary: false
                ),
            ],
            activeWindowId: "w1",
            selfPid: 99
        )
        XCTAssertEqual(try core.wmSetSnapshot(snap), 2)

        let search = try core.search(query: ":secret", now: 1_760_000_000)
        XCTAssertEqual(search.mode, "window")
        XCTAssertEqual(search.results.first?.value, "w1")

        let plan = try core.wmPlanAction(windowId: "w1", action: "next_monitor")
        XCTAssertEqual(plan.kind, "move_resize")
        XCTAssertEqual(plan.targetMonitorId, "m2")

        let (beginView, _) = try core.wmSwitcher(op: "begin", reverse: false)
        XCTAssertEqual(beginView?.selectedId, "w2")
        let (_, releaseDecision) = try core.wmSwitcher(op: "release")
        XCTAssertEqual(releaseDecision?.status, "activate")
        XCTAssertEqual(releaseDecision?.windowId, "w2")

        let planned = try core.wmPlanShortcuts(
            platform: "macos",
            launcherHotkey: "control+space",
            occupied: [CoreOccupiedShortcut(chord: "option+tab", source: "Other app")]
        )
        XCTAssertEqual(planned.first { $0.action == "switcher_next" }?.status, "conflict")

        let wmDisk = try String(
            contentsOf: dir.appendingPathComponent("window-management.json"),
            encoding: .utf8
        )
        XCTAssertFalse(wmDisk.contains("Local Secret Tab"))
    }

    func testBridgeScreenRecordingCapabilityAndSelectedWindowCloseBeforeRelease() throws {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("keyriven-wm-reg-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let core = try KeyrivenCore(usagePath: dir.appendingPathComponent("usage.json").path)
        let caps = try core.wmSetCapabilities(
            platform: "macos",
            accessibilityGranted: true,
            screenRecordingGranted: true
        )
        XCTAssertEqual(caps.operations.first { $0.op == "thumbnails" }?.status, "supported")

        let mon = CoreMonitorInfo(
            id: "m1",
            name: "Main",
            frame: CoreRect(x: 0, y: 0, width: 1440, height: 900),
            workArea: CoreRect(x: 0, y: 24, width: 1440, height: 876),
            scaleFactor: 2.0,
            primary: true
        )
        let w1 = CoreWindowInfo(id: "w1", pid: 10, appName: "App1", title: "One", monitorId: "m1", active: true)
        let w2 = CoreWindowInfo(id: "w2", pid: 20, appName: "App2", title: "Two", monitorId: "m1")
        let w3 = CoreWindowInfo(id: "w3", pid: 30, appName: "App3", title: "Three", monitorId: "m1")

        _ = try core.wmSetSnapshot(CoreWindowSnapshot(windows: [w1, w2, w3], monitors: [mon], activeWindowId: "w1"))
        let (beginView, _) = try core.wmSwitcher(op: "begin", reverse: false)
        XCTAssertEqual(beginView?.selectedId, "w2")

        // Selected window closes right before modifier release.
        _ = try core.wmSetSnapshot(CoreWindowSnapshot(windows: [w1, w3], monitors: [mon], activeWindowId: "w1"))
        let (_, decision) = try core.wmSwitcher(op: "release")
        XCTAssertEqual(decision?.status, "unavailable")
    }
}
