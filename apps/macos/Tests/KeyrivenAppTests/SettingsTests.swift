import AppKit
import Carbon.HIToolbox
import XCTest
@testable import KeyrivenApp

final class SettingsTests: XCTestCase {
    final class FakeHotkeyManager: HotkeyControlling {
        var activeBinding: HotkeyBinding?
        var nextUpdateResult: HotkeyUpdateResult?
        var nextResetResult: HotkeyUpdateResult?
        private(set) var updates: [HotkeyBinding] = []
        private(set) var resetCount = 0

        init(activeBinding: HotkeyBinding? = nil) {
            self.activeBinding = activeBinding
        }

        func update(binding: HotkeyBinding) -> HotkeyUpdateResult {
            updates.append(binding)
            if let result = nextUpdateResult {
                nextUpdateResult = nil
                if case .applied(let actual) = result {
                    activeBinding = actual
                }
                return result
            }
            activeBinding = binding
            return .applied(binding)
        }

        func resetToDefault() -> HotkeyUpdateResult {
            resetCount += 1
            if let result = nextResetResult {
                nextResetResult = nil
                if case .applied(let actual) = result {
                    activeBinding = actual
                }
                return result
            }
            guard let fallback = HotkeyPlanner.defaults.first else { return .unavailable }
            activeBinding = fallback
            return .applied(fallback)
        }
    }

    override func setUp() {
        super.setUp()
        _ = NSApplication.shared
        _ = NSApp.setActivationPolicy(.accessory)
    }

    private func keyEvent(
        _ keyCode: UInt16,
        characters: String,
        flags: NSEvent.ModifierFlags = []
    ) throws -> NSEvent {
        try XCTUnwrap(NSEvent.keyEvent(
            with: .keyDown,
            location: .zero,
            modifierFlags: flags,
            timestamp: ProcessInfo.processInfo.systemUptime,
            windowNumber: 0,
            context: nil,
            characters: characters,
            charactersIgnoringModifiers: characters,
            isARepeat: false,
            keyCode: keyCode
        ))
    }

    private func makeStore() -> (HotkeyPreferenceStore, UserDefaults, String) {
        let suite = "keyriven-settings-tests-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        return (HotkeyPreferenceStore(defaults: defaults), defaults, suite)
    }

    func testPreferenceStorePersistsLoadsAndResetsBinding() throws {
        let (store, defaults, suite) = makeStore()
        defer { defaults.removePersistentDomain(forName: suite) }
        XCTAssertNil(store.load())
        XCTAssertNil(store.storedToken)

        let custom = try XCTUnwrap(HotkeyPlanner.recorded(
            keyCode: 40,
            modifiers: UInt32(controlKey | shiftKey)
        ))
        store.save(custom)
        XCTAssertEqual(store.storedToken, "control+shift+k")
        XCTAssertEqual(store.load(), custom)
        XCTAssertEqual(
            HotkeyPreferenceStore(defaults: defaults).load(),
            custom,
            "a fresh store instance should read the persisted token"
        )

        store.reset()
        XCTAssertNil(store.load())
        XCTAssertNil(store.storedToken)
    }

    func testShortcutRecorderCapturesValidChordCancelsEscapeAndRejectsPlainKey() throws {
        XCTAssertTrue(Thread.isMainThread)
        let recorder = ShortcutRecorderView(frame: .zero)
        let initial = try XCTUnwrap(HotkeyPlanner.parse("control+space"))
        recorder.setBinding(initial)
        var recorded: [HotkeyBinding] = []
        var invalidCount = 0
        var cancelCount = 0
        recorder.onRecord = { recorded.append($0) }
        recorder.onInvalidKey = { invalidCount += 1 }
        recorder.onCancel = { cancelCount += 1 }

        XCTAssertTrue(recorder.accessibilityPerformPress())
        XCTAssertTrue(recorder.isRecording)
        let plain = try keyEvent(40, characters: "k")
        XCTAssertTrue(recorder.handleKeyDown(plain))
        XCTAssertEqual(invalidCount, 1)
        XCTAssertTrue(recorder.isRecording)
        XCTAssertEqual(recorder.displayedBinding, initial)

        let escape = try keyEvent(53, characters: "\u{1b}")
        XCTAssertTrue(recorder.handleKeyDown(escape))
        XCTAssertFalse(recorder.isRecording)
        XCTAssertEqual(cancelCount, 1)
        XCTAssertEqual(recorder.displayedBinding, initial)

        XCTAssertTrue(recorder.accessibilityPerformPress())
        let customEvent = try keyEvent(40, characters: "k", flags: [.control, .shift])
        XCTAssertTrue(recorder.handleKeyDown(customEvent))
        let recordedBinding = try XCTUnwrap(recorded.last)
        XCTAssertEqual(recordedBinding.token, "control+shift+k")
        XCTAssertEqual(recordedBinding.displayName, "⌃⇧K")
        XCTAssertFalse(recorder.isRecording)
        XCTAssertEqual(recorder.displayedBinding, recordedBinding)
    }

    func testSettingsWindowPersistsAppliedShortcutAndRefreshesDisplayCallback() throws {
        XCTAssertTrue(Thread.isMainThread)
        let (store, defaults, suite) = makeStore()
        defer { defaults.removePersistentDomain(forName: suite) }
        let initial = try XCTUnwrap(HotkeyPlanner.parse("control+space"))
        let manager = FakeHotkeyManager(activeBinding: initial)
        var displayUpdates: [HotkeyBinding?] = []
        let controller = SettingsWindowController(
            manager: manager,
            store: store,
            onBindingChanged: { displayUpdates.append($0) }
        )
        controller.present()
        XCTAssertEqual(controller.window?.title, "Keyriven Settings")
        XCTAssertEqual(controller.recorderView.displayedBinding, initial)
        XCTAssertEqual(controller.recorderView.accessibilityLabel(), "Global shortcut recorder")
        XCTAssertEqual(controller.resetButton.accessibilityLabel(), "Reset shortcut to default")

        XCTAssertTrue(controller.recorderView.accessibilityPerformPress())
        let custom = try XCTUnwrap(HotkeyPlanner.recorded(
            keyCode: 40,
            modifiers: UInt32(controlKey | shiftKey)
        ))
        let event = try keyEvent(40, characters: "k", flags: [.control, .shift])
        XCTAssertTrue(controller.recorderView.handleKeyDown(event))
        XCTAssertEqual(manager.updates.last, custom)
        XCTAssertEqual(store.load(), custom)
        XCTAssertEqual(controller.recorderView.displayedBinding, custom)
        XCTAssertEqual(displayUpdates.last, custom)
        XCTAssertTrue(controller.statusLabel.stringValue.contains("Shortcut updated"))
        controller.close()
    }

    func testSettingsConflictKeepsPriorRegistrationStoreAndDisplay() throws {
        XCTAssertTrue(Thread.isMainThread)
        let (store, defaults, suite) = makeStore()
        defer { defaults.removePersistentDomain(forName: suite) }
        let active = try XCTUnwrap(HotkeyPlanner.parse("control+shift+k"))
        let manager = FakeHotkeyManager(activeBinding: active)
        store.save(active)
        var displayUpdates: [HotkeyBinding?] = []
        let controller = SettingsWindowController(
            manager: manager,
            store: store,
            onBindingChanged: { displayUpdates.append($0) }
        )
        controller.present()

        let desired = try XCTUnwrap(HotkeyPlanner.parse("option+space"))
        manager.nextUpdateResult = .conflict(desired)
        XCTAssertTrue(controller.recorderView.accessibilityPerformPress())
        let event = try keyEvent(49, characters: " ", flags: [.option])
        XCTAssertTrue(controller.recorderView.handleKeyDown(event))

        XCTAssertEqual(manager.activeBinding, active)
        XCTAssertEqual(store.load(), active, "failed update must not overwrite persisted choice")
        XCTAssertEqual(controller.recorderView.displayedBinding, active)
        XCTAssertTrue(controller.statusLabel.stringValue.contains("already in use"))
        XCTAssertTrue(controller.statusLabel.stringValue.contains("Keeping ⌃⇧K"))
        XCTAssertEqual(displayUpdates.last, active)
        controller.close()
    }

    func testSettingsResetPersistsClearedChoiceAndConflictKeepsOldBinding() throws {
        XCTAssertTrue(Thread.isMainThread)
        let (store, defaults, suite) = makeStore()
        defer { defaults.removePersistentDomain(forName: suite) }
        let active = try XCTUnwrap(HotkeyPlanner.parse("control+shift+k"))
        let defaultBinding = try XCTUnwrap(HotkeyPlanner.parse("control+space"))
        let manager = FakeHotkeyManager(activeBinding: active)
        store.save(active)
        var displayUpdates: [HotkeyBinding?] = []
        let controller = SettingsWindowController(
            manager: manager,
            store: store,
            onBindingChanged: { displayUpdates.append($0) }
        )
        controller.present()

        controller.resetShortcut(nil)
        XCTAssertNil(store.load())
        XCTAssertEqual(manager.activeBinding, defaultBinding)
        XCTAssertEqual(controller.recorderView.displayedBinding, defaultBinding)
        XCTAssertEqual(displayUpdates.last, defaultBinding)
        XCTAssertTrue(controller.statusLabel.stringValue.contains("Reset to ⌃Space"))

        // A reset that cannot find a free candidate keeps the prior binding.
        store.save(active)
        manager.activeBinding = active
        manager.nextResetResult = .conflict(defaultBinding)
        controller.refreshDisplay()
        controller.resetShortcut(nil)
        XCTAssertNil(store.load())
        XCTAssertEqual(manager.activeBinding, active)
        XCTAssertEqual(controller.recorderView.displayedBinding, active)
        XCTAssertEqual(displayUpdates.last, active)
        XCTAssertTrue(controller.statusLabel.stringValue.contains("already in use"))
        controller.close()
    }

    func testSettingsMenuItemIsAccessibleAndUsesCommandComma() throws {
        let target = NSObject()
        let item = AppDelegate.makeSettingsMenuItem(target: target)
        XCTAssertEqual(item.title, "Settings…")
        XCTAssertEqual(item.action, #selector(AppDelegate.openSettings(_:)))
        XCTAssertEqual(item.keyEquivalent, ",")
        XCTAssertEqual(item.keyEquivalentModifierMask, [.command])
        XCTAssertTrue((item.target as AnyObject?) === target)
        XCTAssertEqual(item.accessibilityLabel(), "Settings")
    }
}
