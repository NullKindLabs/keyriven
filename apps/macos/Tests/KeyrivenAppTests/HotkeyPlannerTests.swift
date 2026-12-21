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

    func testDefaultsUseControlSpaceThenOptionSpaceAndNeverAutoRegisterCommandSpace() {
        let candidates = HotkeyPlanner.candidates(override: nil)
        XCTAssertEqual(candidates.first?.token, "control+space")
        XCTAssertEqual(candidates.first?.displayName, "⌃Space")
        XCTAssertEqual(candidates.dropFirst().first?.token, "option+space")
        XCTAssertEqual(candidates.dropFirst().first?.displayName, "⌥Space")
        XCTAssertFalse(candidates.contains { $0.token == "cmd+space" })

        let commandSpace = chord(HotkeyPlanner.spaceKeyCode, UInt32(cmdKey))
        var sawCommandSpace = false
        let selected = HotkeyPlanner.select(override: nil, occupied: []) { binding in
            if binding.chord == commandSpace {
                sawCommandSpace = true
            }
            return true
        }
        XCTAssertEqual(selected?.token, "control+space")
        XCTAssertFalse(sawCommandSpace, "Cmd+Space must not even be attempted by default")
    }

    func testSystemHotkeyMergeHonorsInputSourceOccupancyFromPlist() {
        let commandSpace = chord(49, UInt32(cmdKey))
        let controlSpace = chord(49, UInt32(controlKey))
        let entries: [String: Any] = [
            "60": symbolicEntry(keyCode: 49, modifiers: 262_144), // input source ⌃Space
            "61": symbolicEntry(keyCode: 49, modifiers: 786_432), // input source ⌃⌥Space
        ]
        let merged = HotkeyPlanner.mergeSystemHotkeys(
            live: [commandSpace],
            plistEntries: entries
        )
        XCTAssertTrue(merged.contains(commandSpace))
        XCTAssertTrue(merged.contains(controlSpace))
        XCTAssertTrue(merged.contains(chord(49, UInt32(controlKey | optionKey))))

        // A partial live list still yields to an input-source shortcut.
        let selected = HotkeyPlanner.select(
            override: nil,
            occupied: merged
        ) { _ in true }
        XCTAssertEqual(selected?.token, "option+space")

        // Explicit override also yields when input sources own the chord.
        let override = HotkeyPlanner.select(
            override: "control+space",
            occupied: merged
        ) { _ in true }
        XCTAssertEqual(override?.token, "option+space")

        let fallback = HotkeyPlanner.mergeSystemHotkeys(live: nil, plistEntries: nil)
        XCTAssertTrue(fallback.contains(commandSpace))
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
            occupied: [controlSpace]
        ) { _ in true }
        XCTAssertEqual(afterSystemConflict?.token, "option+space")

        let afterRegistrationCollision = HotkeyPlanner.select(
            override: nil,
            occupied: []
        ) { binding in
            binding.chord != controlSpace
        }
        XCTAssertEqual(afterRegistrationCollision?.token, "option+space")

        let afterTwoConflicts = HotkeyPlanner.select(
            override: nil,
            occupied: [controlSpace, optionSpace]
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
            ["control+space", "option+space", "cmd+shift+space", "option+shift+space", "control+option+space"]
        )
    }

    func testExplicitOverrideAndPreferredBindingAreRespectedButStillRespectOccupancy() throws {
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
        XCTAssertEqual(occupiedCommand?.token, "control+space", "explicit request still yields to Spotlight")

        let custom = try XCTUnwrap(HotkeyPlanner.recorded(
            keyCode: 40,
            modifiers: UInt32(controlKey | shiftKey)
        ))
        let preferred = HotkeyPlanner.select(
            override: nil,
            occupied: [],
            preferred: custom
        ) { _ in true }
        XCTAssertEqual(preferred, custom)
        XCTAssertEqual(preferred?.displayName, "⌃⇧K")

        let overrideWins = HotkeyPlanner.select(
            override: "option+space",
            occupied: [],
            preferred: custom
        ) { _ in true }
        XCTAssertEqual(overrideWins?.token, "option+space")

        let preferredConflicts = HotkeyPlanner.select(
            override: nil,
            occupied: [custom.chord],
            preferred: custom
        ) { _ in true }
        XCTAssertEqual(preferredConflicts?.token, "control+space")

        let allOccupied = HotkeyPlanner.select(
            override: nil,
            occupied: Set(HotkeyPlanner.candidates(override: nil).map(\.chord))
        ) { _ in true }
        XCTAssertNil(allOccupied)
    }

    func testRecordedBindingsRoundTripThroughTokenParser() throws {
        let recorded = try XCTUnwrap(HotkeyPlanner.recorded(
            keyCode: 40,
            modifiers: UInt32(controlKey | shiftKey)
        ))
        XCTAssertEqual(recorded.token, "control+shift+k")
        XCTAssertEqual(recorded.displayName, "⌃⇧K")
        XCTAssertEqual(HotkeyPlanner.parse(recorded.token), recorded)

        let controlSpace = try XCTUnwrap(HotkeyPlanner.recorded(
            keyCode: 49,
            modifiers: UInt32(NSEvent.ModifierFlags.control.rawValue)
        ))
        XCTAssertEqual(controlSpace.token, "control+space")
        XCTAssertEqual(controlSpace.displayName, "⌃Space")
        XCTAssertEqual(HotkeyPlanner.parse("control+space"), controlSpace)
        XCTAssertEqual(HotkeyPlanner.parse("ctrl+space"), controlSpace)

        let functionKey = try XCTUnwrap(HotkeyPlanner.recorded(
            keyCode: 122,
            modifiers: UInt32(optionKey)
        ))
        XCTAssertEqual(functionKey.token, "option+f1")
        XCTAssertEqual(functionKey.displayName, "⌥F1")
        XCTAssertEqual(HotkeyPlanner.parse(functionKey.token), functionKey)

        XCTAssertNil(HotkeyPlanner.recorded(keyCode: 49, modifiers: 0))
        XCTAssertNil(HotkeyPlanner.parse("control+"))
        XCTAssertNil(HotkeyPlanner.parse("not+a+key"))
        XCTAssertNil(HotkeyPlanner.parse("space"))
        let unknown = try XCTUnwrap(HotkeyPlanner.recorded(
            keyCode: 250,
            modifiers: UInt32(controlKey)
        ))
        XCTAssertEqual(unknown.token, "control+key250")
        XCTAssertEqual(HotkeyPlanner.parse(unknown.token), unknown)
    }

    func testRegistrationConflictPreservesPreviousBindingAndHandle() throws {
        let oldBinding = try XCTUnwrap(HotkeyPlanner.recorded(
            keyCode: 49,
            modifiers: UInt32(controlKey)
        ))
        let newBinding = try XCTUnwrap(HotkeyPlanner.recorded(
            keyCode: 40,
            modifiers: UInt32(controlKey | shiftKey)
        ))
        var nextHandle = 0
        var events: [String] = []
        var occupied = Set<HotkeyChord>()
        var allowRegistration = true
        let model = HotkeyRegistrationModel<Int>(
            occupied: { occupied },
            register: { binding in
                events.append("register:\(binding.token)")
                guard allowRegistration else { return nil }
                nextHandle += 1
                return nextHandle
            },
            unregister: { handle in
                events.append("unregister:\(handle)")
            }
        )

        XCTAssertEqual(model.apply(oldBinding), .applied(oldBinding))
        XCTAssertEqual(model.activeBinding, oldBinding)
        XCTAssertEqual(events, ["register:control+space"])

        allowRegistration = false
        XCTAssertEqual(model.apply(newBinding), .conflict(newBinding))
        XCTAssertEqual(model.activeBinding, oldBinding)
        XCTAssertEqual(events, ["register:control+space", "register:control+shift+k"])

        allowRegistration = true
        occupied = [newBinding.chord]
        XCTAssertEqual(model.apply(newBinding), .conflict(newBinding))
        XCTAssertEqual(model.activeBinding, oldBinding)
        XCTAssertEqual(events, ["register:control+space", "register:control+shift+k"])

        occupied = []
        XCTAssertEqual(model.apply(newBinding), .applied(newBinding))
        XCTAssertEqual(model.activeBinding, newBinding)
        XCTAssertEqual(
            events,
            [
                "register:control+space",
                "register:control+shift+k",
                "register:control+shift+k",
                "unregister:1",
            ]
        )
        XCTAssertEqual(model.activeBinding?.token, "control+shift+k")
    }

    func testResetToDefaultFallsBackSafelyAndKeepsOldOnConflict() throws {
        let custom = try XCTUnwrap(HotkeyPlanner.recorded(
            keyCode: 40,
            modifiers: UInt32(controlKey | shiftKey)
        ))
        var occupied = Set<HotkeyChord>([chord(49, UInt32(controlKey))])
        var nextHandle = 0
        var unregistered: [Int] = []
        var allowRegistration = true
        let model = HotkeyRegistrationModel<Int>(
            occupied: { occupied },
            register: { _ in
                guard allowRegistration else { return nil }
                nextHandle += 1
                return nextHandle
            },
            unregister: { unregistered.append($0) }
        )
        XCTAssertEqual(model.apply(custom), .applied(custom))
        let expectedFallback = try XCTUnwrap(HotkeyPlanner.candidates(override: nil).dropFirst().first)
        XCTAssertEqual(model.resetToDefault(), .applied(expectedFallback))
        XCTAssertEqual(model.activeBinding?.token, "option+space")
        XCTAssertEqual(unregistered, [1])

        // If every default candidate is occupied, prior registration survives.
        let keepOld = try XCTUnwrap(HotkeyPlanner.recorded(
            keyCode: 40,
            modifiers: UInt32(controlKey | shiftKey)
        ))
        XCTAssertEqual(model.apply(keepOld), .applied(keepOld))
        let beforeUnregister = unregistered
        occupied = Set(HotkeyPlanner.candidates(override: nil).map(\.chord))
        guard case .conflict = model.resetToDefault() else {
            return XCTFail("expected conflict when all defaults are occupied")
        }
        XCTAssertEqual(model.activeBinding, keepOld)
        XCTAssertEqual(unregistered, beforeUnregister)

        allowRegistration = false
        occupied = []
        guard case .conflict = model.resetToDefault() else {
            return XCTFail("expected conflict when registration rejects all defaults")
        }
        XCTAssertEqual(model.activeBinding, keepOld)
        XCTAssertEqual(unregistered, beforeUnregister)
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
