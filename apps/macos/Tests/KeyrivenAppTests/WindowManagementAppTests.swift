import AppKit
import Carbon.HIToolbox
import KeyrivenBridge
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

    func testWindowCandidateMatcherPreventsSameFrameCollisionAndUsesTitleAndRetainedID() {
        let sameFrame = CoreRect(x: 100, y: 100, width: 1200, height: 800)

        // Two identical-frame VS Code windows with distinct titles match 1-to-1 cleanly.
        let ax = [
            AXWindowDescriptor(localIndex: 0, pid: 42, frame: sameFrame, title: "repo-a — VS Code", retainedWindowId: nil),
            AXWindowDescriptor(localIndex: 1, pid: 42, frame: sameFrame, title: "repo-b — VS Code", retainedWindowId: nil),
        ]
        let cg = [
            CGWindowCandidate(windowId: 202, ownerPid: 42, frame: sameFrame, title: "repo-b — VS Code", isOnScreen: true, orderIndex: 0),
            CGWindowCandidate(windowId: 101, ownerPid: 42, frame: sameFrame, title: "repo-a — VS Code", isOnScreen: true, orderIndex: 1),
        ]
        let matches = WindowCandidateMatcher.match(axWindows: ax, cgCandidates: cg)
        XCTAssertEqual(matches[0], WindowMatchResult(localIndex: 0, matchedWindowId: 101, ambiguous: false))
        XCTAssertEqual(matches[1], WindowMatchResult(localIndex: 1, matchedWindowId: 202, ambiguous: false))

        // Without titles or retained identity, identical frames are marked ambiguous (never guessed!).
        let untitledAX = [
            AXWindowDescriptor(localIndex: 0, pid: 42, frame: sameFrame, title: "", retainedWindowId: nil),
            AXWindowDescriptor(localIndex: 1, pid: 42, frame: sameFrame, title: "", retainedWindowId: nil),
        ]
        let untitledCG = [
            CGWindowCandidate(windowId: 101, ownerPid: 42, frame: sameFrame, title: "", isOnScreen: true, orderIndex: 0),
            CGWindowCandidate(windowId: 202, ownerPid: 42, frame: sameFrame, title: "", isOnScreen: true, orderIndex: 1),
        ]
        let ambig = WindowCandidateMatcher.match(axWindows: untitledAX, cgCandidates: untitledCG)
        XCTAssertNil(ambig[0].matchedWindowId)
        XCTAssertTrue(ambig[0].ambiguous)
        XCTAssertNil(ambig[1].matchedWindowId)
        XCTAssertTrue(ambig[1].ambiguous)

        // Two AX candidates competing for ONE CG candidate must fail reciprocal 1-to-1 check.
        let twoAXOneCG = WindowCandidateMatcher.match(
            axWindows: untitledAX,
            cgCandidates: [
                CGWindowCandidate(windowId: 303, ownerPid: 42, frame: sameFrame, title: "", isOnScreen: true, orderIndex: 0),
            ]
        )
        XCTAssertNil(twoAXOneCG[0].matchedWindowId)
        XCTAssertTrue(twoAXOneCG[0].ambiguous)
        XCTAssertNil(twoAXOneCG[1].matchedWindowId)
        XCTAssertTrue(twoAXOneCG[1].ambiguous)
    }

    func testRegistryFallbackWindowIDStaysStableAcrossReordering() {
        let registry = MacWindowRegistry()
        let elA = AXUIElementCreateApplication(1111)
        let elB = AXUIElementCreateApplication(2222)
        let idA1 = registry.fallbackWindowId(for: elA)
        let idB1 = registry.fallbackWindowId(for: elB)
        XCTAssertNotEqual(idA1, idB1)
        XCTAssertTrue(idA1.hasPrefix("ax:"))
        XCTAssertTrue(idB1.hasPrefix("ax:"))

        // Simulate sibling elA closing and elB remaining at index 0.
        registry.update(axElements: [idB1: elB], cgWindowIDs: [:], retained: [])
        XCTAssertEqual(registry.fallbackWindowId(for: elB), idB1)
        // Re-adding elA allocates a fresh ID rather than reusing an index.
        let idA2 = registry.fallbackWindowId(for: elA)
        XCTAssertNotEqual(idA2, idB1)
        XCTAssertNotEqual(idA2, idA1)
    }

    func testWindowPreviewCacheLRUEvictionClearAndStaleGeneration() {
        let cache = WindowPreviewCache(maxBytes: 1024 * 1024)
        let imgA = NSImage(size: NSSize(width: 10, height: 10))
        let imgB = NSImage(size: NSSize(width: 10, height: 10))
        let imgC = NSImage(size: NSSize(width: 10, height: 10))
        let imgStale = NSImage(size: NSSize(width: 10, height: 10))

        cache.store(imgA, forKey: "a", generation: 2, byteCost: 400_000)
        cache.store(imgB, forKey: "b", generation: 2, byteCost: 400_000)
        // Touch "a" so "b" becomes LRU.
        XCTAssertNotNil(cache.image(forKey: "a"))
        // Adding "c" (400KB) exceeds 1MB, must evict "b" not "a".
        cache.store(imgC, forKey: "c", generation: 2, byteCost: 400_000)
        XCTAssertNotNil(cache.image(forKey: "a"))
        XCTAssertNil(cache.image(forKey: "b"))
        XCTAssertNotNil(cache.image(forKey: "c"))

        // Stale generation write must be discarded.
        cache.store(imgStale, forKey: "a", generation: 1, byteCost: 400_000)
        XCTAssertTrue(cache.image(forKey: "a") === imgA)

        // Clear empties cache and byte accounting.
        cache.clear()
        XCTAssertEqual(cache.count, 0)
        XCTAssertEqual(cache.currentBytes, 0)
        XCTAssertNil(cache.image(forKey: "a"))
    }

    func testSwitcherLayoutCalculatorGridStripListAndNavigation() {
        let screen = CGSize(width: 1440, height: 900)

        let grid = SwitcherLayoutCalculator.metrics(mode: .grid, itemCount: 12, availableSize: screen)
        XCTAssertEqual(grid.mode, .grid)
        XCTAssertGreaterThanOrEqual(grid.columns, 3)
        XCTAssertGreaterThanOrEqual(grid.rows, 3)

        let strip = SwitcherLayoutCalculator.metrics(mode: .strip, itemCount: 10, availableSize: screen)
        XCTAssertEqual(strip.rows, 1)
        XCTAssertEqual(strip.columns, 10)

        let list = SwitcherLayoutCalculator.metrics(mode: .list, itemCount: 12, availableSize: screen)
        XCTAssertEqual(list.columns, 1)
        XCTAssertEqual(list.rows, 12)

        // 2x2 navigation checks.
        XCTAssertEqual(SwitcherLayoutCalculator.nextIndex(current: 0, count: 4, columns: 2, direction: "right"), 1)
        XCTAssertEqual(SwitcherLayoutCalculator.nextIndex(current: 0, count: 4, columns: 2, direction: "down"), 2)
        XCTAssertEqual(SwitcherLayoutCalculator.nextIndex(current: 0, count: 4, columns: 2, direction: "up"), 2)
        XCTAssertEqual(SwitcherLayoutCalculator.nextIndex(current: 0, count: 4, columns: 2, direction: "left"), 3)
    }

    func testWindowCandidateMatcherReservesContestedIDAgainstThreeToOneFrameFallback() {
        let sameFrame = CoreRect(x: 100, y: 100, width: 900, height: 600)
        let axWindows = [
            AXWindowDescriptor(localIndex: 0, pid: 77, frame: sameFrame, title: "X", retainedWindowId: nil),
            AXWindowDescriptor(localIndex: 1, pid: 77, frame: sameFrame, title: "X", retainedWindowId: nil),
            AXWindowDescriptor(localIndex: 2, pid: 77, frame: sameFrame, title: "Y", retainedWindowId: nil),
        ]
        let cgCandidates = [
            CGWindowCandidate(windowId: 501, ownerPid: 77, frame: sameFrame, title: "X", isOnScreen: true, orderIndex: 0),
        ]

        let results = WindowCandidateMatcher.match(axWindows: axWindows, cgCandidates: cgCandidates)
        XCTAssertEqual(results.count, 3)
        // NONE of the 3 windows (especially not "Y"!) may receive contested CG ID 501.
        for result in results {
            XCTAssertNil(result.matchedWindowId, "Window \(result.localIndex) must not steal contested CG ID")
        }
    }
}
