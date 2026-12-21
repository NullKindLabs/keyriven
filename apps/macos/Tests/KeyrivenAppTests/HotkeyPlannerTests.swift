import AppKit
import Carbon.HIToolbox
import XCTest
@testable import KeyrivenApp

final class HotkeyPlannerTests: XCTestCase {
    private func chord(_ keyCode: UInt32, _ modifiers: UInt32) -> HotkeyChord {
        HotkeyChord(keyCode: keyCode, modifiers: modifiers)
    }

    private func symbolicEntry(
        keyCode: UInt32,
        modifiers: UInt32,
        enabled: Bool = true
    ) -> [String: Any] {
        [
            "enabled": enabled,
            "value": [
                "parameters": [
                    NSNumber(value: 65535),
                    NSNumber(value: keyCode),
                    NSNumber(value: modifiers),
                ],
            ],
        ]
    }

    func testDefaultsUseOptionSpaceAndNeverAutoRegisterCommandSpace() {
        let candidates = HotkeyPlanner.candidates(override: nil)
        XCTAssertEqual(candidates.first?.token, "option+space")
        XCTAssertEqual(candidates.first?.displayName, "⌥Space")
        XCTAssertFalse(candidates.contains { $0.token == "cmd+space" })

        let commandSpace = chord(HotkeyPlanner.spaceKeyCode, UInt32(cmdKey))
        var sawCommandSpace = false
        let selected = HotkeyPlanner.select(override: nil, occupied: []) { binding in
            if binding.chord == commandSpace {
                sawCommandSpace = true
            }
            return true
        }
        XCTAssertEqual(selected?.token, "option+space")
        XCTAssertFalse(sawCommandSpace, "Cmd+Space must not even be attempted by default")
    }

    func testSymbolicHotkeyParserUsesAppleParameterOrder() {
        // AppleSymbolicHotKeys parameters are [characterCode, virtualKeyCode,
        // modifierFlags]. Values below mirror Spotlight (Cmd+Space), Spotlight
        // search field (Cmd+Shift+Space), and input-source switching.
        let entries: [String: Any] = [
            "64": symbolicEntry(keyCode: 49, modifiers: 1_048_576), // Cmd+Space
            "65": symbolicEntry(keyCode: 49, modifiers: 1_179_648), // Cmd+Shift+Space
            "60": symbolicEntry(keyCode: 49, modifiers: 1_572_864), // Cmd+Option+Space
            "99": symbolicEntry(keyCode: 49, modifiers: 524_288, enabled: false), // disabled Option+Space
            "100": ["enabled": true],
        ]
        let occupied = HotkeyPlanner.symbolicHotkeys(fromEntries: entries)

        XCTAssertTrue(occupied.contains(chord(49, UInt32(cmdKey))))
        XCTAssertTrue(occupied.contains(chord(49, UInt32(cmdKey | shiftKey))))
        XCTAssertTrue(occupied.contains(chord(49, UInt32(cmdKey | optionKey))))
        XCTAssertFalse(occupied.contains(chord(49, UInt32(optionKey))))
        XCTAssertFalse(occupied.contains(chord(32, UInt32(cmdKey))), "character code is not the key code")
        XCTAssertFalse(occupied.contains(chord(65535, UInt32(cmdKey))))
    }

    func testOccupiedSystemShortcutsAndRegistrationCollisionsFallThrough() {
        let optionSpace = chord(49, UInt32(optionKey))
        let controlSpace = chord(49, UInt32(controlKey))
        let commandShiftSpace = chord(49, UInt32(cmdKey | shiftKey))

        let afterSystemConflict = HotkeyPlanner.select(
            override: nil,
            occupied: [optionSpace]
        ) { _ in true }
        XCTAssertEqual(afterSystemConflict?.token, "control+space")

        let afterRegistrationCollision = HotkeyPlanner.select(
            override: nil,
            occupied: []
        ) { binding in
            binding.chord != optionSpace
        }
        XCTAssertEqual(afterRegistrationCollision?.token, "control+space")

        let afterTwoConflicts = HotkeyPlanner.select(
            override: nil,
            occupied: [optionSpace, controlSpace]
        ) { _ in true }
        XCTAssertEqual(afterTwoConflicts?.token, "cmd+shift+space")
        XCTAssertEqual(afterTwoConflicts?.chord, commandShiftSpace)

        var attempted: [String] = []
        let allRejected = HotkeyPlanner.select(override: nil, occupied: []) { binding in
            attempted.append(binding.token)
            return false
        }
        XCTAssertNil(allRejected)
        XCTAssertEqual(
            attempted,
            ["option+space", "control+space", "cmd+shift+space", "option+shift+space", "control+option+space"]
        )
    }

    func testExplicitOverrideIsRespectedButStillRespectsOccupancy() {
        let explicitOption = HotkeyPlanner.candidates(override: "option+space")
        XCTAssertEqual(explicitOption.first?.token, "option+space")
        XCTAssertEqual(explicitOption.filter { $0.token == "option+space" }.count, 1)

        let explicitControl = HotkeyPlanner.select(override: "control+space", occupied: []) { _ in true }
        XCTAssertEqual(explicitControl?.token, "control+space")

        let explicitCommand = HotkeyPlanner.select(override: "cmd+space", occupied: []) { _ in true }
        XCTAssertEqual(explicitCommand?.token, "cmd+space")
        XCTAssertEqual(explicitCommand?.displayName, "⌘Space")

        let commandSpace = chord(49, UInt32(cmdKey))
        let occupiedCommand = HotkeyPlanner.select(override: "cmd+space", occupied: [commandSpace]) { _ in true }
        XCTAssertEqual(occupiedCommand?.token, "option+space", "explicit request still yields to Spotlight")

        let allOccupied = HotkeyPlanner.select(
            override: nil,
            occupied: Set(HotkeyPlanner.candidates(override: nil).map(\.chord))
        ) { _ in true }
        XCTAssertNil(allOccupied)
    }

    func testModifierNormalizationAcceptsNSEventAndCarbonMasks() {
        let flags = UInt32(NSEvent.ModifierFlags.command.rawValue)
            | UInt32(NSEvent.ModifierFlags.shift.rawValue)
            | UInt32(NSEvent.ModifierFlags.option.rawValue)
            | UInt32(NSEvent.ModifierFlags.control.rawValue)
        XCTAssertEqual(
            HotkeyPlanner.normalizedModifiers(flags),
            UInt32(cmdKey | shiftKey | optionKey | controlKey)
        )
        XCTAssertEqual(HotkeyPlanner.normalizedModifiers(UInt32(cmdKey | optionKey)), UInt32(cmdKey | optionKey))
        XCTAssertEqual(HotkeyPlanner.normalizedModifiers(0), 0)
    }

    func testHotkeyPressGateIgnoresAutoRepeatUntilRelease() {
        var gate = HotkeyPressGate()
        XCTAssertTrue(gate.press())
        XCTAssertFalse(gate.press())
        XCTAssertFalse(gate.press())
        gate.release()
        XCTAssertTrue(gate.press())
        gate.reset()
        XCTAssertTrue(gate.press())
        gate.release()
        XCTAssertFalse(gate.isDown)
    }
}
