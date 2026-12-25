import AppKit
import Carbon.HIToolbox
import XCTest
@testable import KeyrivenApp

final class WindowManagementAppTests: XCTestCase {
    func testCarbonHotKeyRouterIsolatesLauncherAndWindowManagementSignaturesAndIDs() {
        let launcherSig = HotkeyManager.signature
        let wmSig = WindowManagementCoordinator.hotkeySignature
        let foreignSig: OSType = 0x4652_474E // 'FRGN'

        XCTAssertNotEqual(launcherSig, wmSig)

        // Main launcher handler accepts only its signature and active ID.
        XCTAssertTrue(
            CarbonHotKeyRouter.shouldHandle(
                expectedSignature: launcherSig,
                registeredIDs: [1],
                receivedSignature: launcherSig,
                receivedID: 1
            )
        )
        XCTAssertFalse(
            CarbonHotKeyRouter.shouldHandle(
                expectedSignature: launcherSig,
                registeredIDs: [1],
                receivedSignature: wmSig,
                receivedID: 1
            )
        )
        XCTAssertFalse(
            CarbonHotKeyRouter.shouldHandle(
                expectedSignature: launcherSig,
                registeredIDs: [1],
                receivedSignature: launcherSig,
                receivedID: 2
            )
        )

        // WM handler declines launcher signature, foreign signature, and unregistered IDs.
        XCTAssertTrue(
            CarbonHotKeyRouter.shouldHandle(
                expectedSignature: wmSig,
                registeredIDs: [10, 11],
                receivedSignature: wmSig,
                receivedID: 10
            )
        )
        XCTAssertFalse(
            CarbonHotKeyRouter.shouldHandle(
                expectedSignature: wmSig,
                registeredIDs: [10, 11],
                receivedSignature: launcherSig,
                receivedID: 10
            )
        )
        XCTAssertFalse(
            CarbonHotKeyRouter.shouldHandle(
                expectedSignature: wmSig,
                registeredIDs: [10, 11],
                receivedSignature: foreignSig,
                receivedID: 10
            )
        )
        XCTAssertFalse(
            CarbonHotKeyRouter.shouldHandle(
                expectedSignature: wmSig,
                registeredIDs: [10, 11],
                receivedSignature: wmSig,
                receivedID: 99
            )
        )
    }

    func testSwitcherLifecycleHandlesCustomChordsFastReleaseAndEscapeCancellation() {
        var lifecycle = SwitcherLifecycle()

        // Fast tap-and-release before begin runs commits immediately without opening HUD.
        XCTAssertEqual(
            lifecycle.begin(carbonModifiers: UInt32(optionKey), currentFlags: []),
            .commitImmediately
        )
        XCTAssertFalse(lifecycle.isActive)

        // Option+Shift+Tab tracks Option only so lifting Shift keeps cycling.
        let openOpt = lifecycle.begin(
            carbonModifiers: UInt32(optionKey | shiftKey),
            currentFlags: [.option, .shift]
        )
        guard case .open(let gen1, let mask1) = openOpt else {
            return XCTFail("Expected open state, got \(openOpt)")
        }
        XCTAssertEqual(mask1, [.option])
        XCTAssertEqual(lifecycle.flagsChanged(generation: gen1, currentFlags: [.option]), .ignore)
        XCTAssertEqual(lifecycle.flagsChanged(generation: gen1, currentFlags: []), .commit)
        XCTAssertFalse(lifecycle.isActive)

        // Escape cancels and invalidates the generation so subsequent modifier release is ignored.
        let openCtrlAlt = lifecycle.begin(
            carbonModifiers: UInt32(controlKey | optionKey | shiftKey),
            currentFlags: [.control, .option, .shift]
        )
        guard case .open(let gen2, let mask2) = openCtrlAlt else {
            return XCTFail("Expected open state, got \(openCtrlAlt)")
        }
        XCTAssertEqual(mask2, [.control, .option])
        XCTAssertEqual(lifecycle.flagsChanged(generation: gen2, currentFlags: [.control, .option]), .ignore)
        XCTAssertEqual(lifecycle.cancel(generation: gen2), .cancel)
        XCTAssertFalse(lifecycle.isActive)
        XCTAssertEqual(lifecycle.flagsChanged(generation: gen2, currentFlags: []), .ignore)

        // Releasing either base modifier of a Ctrl+Alt chord commits.
        let openCtrlAlt2 = lifecycle.begin(
            carbonModifiers: UInt32(controlKey | optionKey),
            currentFlags: [.control, .option]
        )
        guard case .open(let gen3, _) = openCtrlAlt2 else {
            return XCTFail("Expected open state, got \(openCtrlAlt2)")
        }
        XCTAssertEqual(lifecycle.flagsChanged(generation: gen3, currentFlags: [.control]), .commit)

        // Shift-only custom binding tracks Shift instead of defaulting to Option.
        let openShift = lifecycle.begin(
            carbonModifiers: UInt32(shiftKey),
            currentFlags: [.shift]
        )
        guard case .open(let gen4, let mask4) = openShift else {
            return XCTFail("Expected open state, got \(openShift)")
        }
        XCTAssertEqual(mask4, [.shift])
        XCTAssertEqual(lifecycle.flagsChanged(generation: gen4, currentFlags: [.option]), .commit)

        // Empty modifier mask never leaves HUD stuck.
        XCTAssertEqual(
            lifecycle.begin(carbonModifiers: 0, currentFlags: [.option]),
            .commitImmediately
        )

        // Escape combinations cover held chord, held chord + Shift, and bare Escape.
        XCTAssertEqual(
            SwitcherLifecycle.escapeModifierCombinations(forCarbonModifiers: UInt32(optionKey)),
            [UInt32(optionKey), UInt32(optionKey | shiftKey), 0]
        )
        XCTAssertEqual(
            SwitcherLifecycle.escapeModifierCombinations(forCarbonModifiers: UInt32(controlKey | optionKey | shiftKey)),
            [UInt32(controlKey | optionKey), UInt32(controlKey | optionKey | shiftKey), 0]
        )
        XCTAssertEqual(
            SwitcherLifecycle.escapeModifierCombinations(forCarbonModifiers: UInt32(shiftKey)),
            [UInt32(shiftKey), 0]
        )
        XCTAssertEqual(
            SwitcherLifecycle.escapeModifierCombinations(forCarbonModifiers: 0),
            [0]
        )
    }
}
