import AppKit
import ApplicationServices
import Carbon.HIToolbox
import KeyrivenBridge

// MARK: - macOS Accessibility window adapter

/// Native macOS window adapter using Accessibility (`AXUIElement`) and
/// single-pass `CGWindowListCopyWindowInfo` with 1-to-1 candidate matching.
/// Window titles stay in transient memory only.
final class MacWindowAdapter {
    let registry = MacWindowRegistry()

    var isAccessibilityGranted: Bool {
        AXIsProcessTrusted()
    }

    func requestAccessibilityPrompt() -> Bool {
        let key = kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String
        let options = [key: true] as CFDictionary
        return AXIsProcessTrustedWithOptions(options)
    }

    func openAccessibilitySettings() {
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility") {
            NSWorkspace.shared.open(url)
        }
    }

    /// Convert an AppKit bottom-left screen rect into unified top-left AX coordinates.
    private static func appKitToAX(_ rect: NSRect, primaryHeight: CGFloat) -> CoreRect {
        let topLeftY = primaryHeight - rect.maxY
        return CoreRect(
            x: Int32(rect.minX.rounded()),
            y: Int32(topLeftY.rounded()),
            width: Int32(max(0, rect.width).rounded()),
            height: Int32(max(0, rect.height).rounded())
        )
    }

    func monitors() -> [CoreMonitorInfo] {
        let screens = NSScreen.screens
        guard let primary = screens.first(where: { $0.frame.origin == .zero }) ?? screens.first else {
            return []
        }
        let primaryHeight = primary.frame.height
        return screens.enumerated().map { idx, screen in
            let frame = Self.appKitToAX(screen.frame, primaryHeight: primaryHeight)
            let work = Self.appKitToAX(screen.visibleFrame, primaryHeight: primaryHeight)
            let displayID = (screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber)?.uint32Value
            let id = displayID.map { String($0) } ?? "screen-\(idx)"
            let name = screen.localizedName.isEmpty ? "Display \(idx + 1)" : screen.localizedName
            return CoreMonitorInfo(
                id: id,
                name: name,
                frame: frame,
                workArea: work,
                scaleFactor: Double(screen.backingScaleFactor),
                primary: screen == primary
            )
        }
    }

    func snapshot() -> CoreWindowSnapshot {
        let selfPid = UInt32(ProcessInfo.processInfo.processIdentifier)
        let currentMonitors = monitors()
        guard isAccessibilityGranted else {
            registry.clear()
            return CoreWindowSnapshot(
                windows: [],
                monitors: currentMonitors,
                activeWindowId: nil,
                selfPid: selfPid,
                selfWindowIds: [],
                physicalCoordinates: false
            )
        }

        // Single CGWindowList pass for the entire snapshot (no N full queries per AX window).
        let (cgByPid, onScreenPidOrder) = registry.fetchCGCandidates()
        let monitorsById = Dictionary(uniqueKeysWithValues: currentMonitors.map { ($0.id, $0) })

        var nextElements: [String: AXUIElement] = [:]
        var nextCGIDs: [String: CGWindowID] = [:]
        var nextRetained: [(element: AXUIElement, windowId: CGWindowID)] = []
        var result: [CoreWindowInfo] = []
        var activeId: String?

        let frontApp = NSWorkspace.shared.frontmostApplication
        let frontPid = frontApp.map { pid_t($0.processIdentifier) }
        var seenPids = Set<pid_t>()
        var orderedApps: [NSRunningApplication] = []
        for pid in onScreenPidOrder {
            if pid == pid_t(selfPid) || !seenPids.insert(pid).inserted { continue }
            if let app = NSRunningApplication(processIdentifier: pid), app.activationPolicy == .regular {
                orderedApps.append(app)
            }
        }
        for app in NSWorkspace.shared.runningApplications where app.activationPolicy == .regular {
            let pid = app.processIdentifier
            if pid == pid_t(selfPid) || !seenPids.insert(pid).inserted { continue }
            orderedApps.append(app)
        }

        for app in orderedApps {
            let pid = app.processIdentifier
            let appElement = AXUIElementCreateApplication(pid)
            var windowsValue: CFTypeRef?
            let err = AXUIElementCopyAttributeValue(appElement, kAXWindowsAttribute as CFString, &windowsValue)
            guard err == .success, let axWins = windowsValue as? [AXUIElement] else { continue }

            var focusedEl: AXUIElement?
            if pid == frontPid {
                var fVal: CFTypeRef?
                if AXUIElementCopyAttributeValue(appElement, kAXFocusedWindowAttribute as CFString, &fVal) == .success,
                   let fRef = fVal,
                   CFGetTypeID(fRef) == AXUIElementGetTypeID()
                {
                    focusedEl = unsafeBitCast(fRef, to: AXUIElement.self)
                }
            }

            let appName = app.localizedName ?? app.bundleIdentifier ?? "Application"
            let appBundleId = app.bundleIdentifier
            let appHidden = app.isHidden

            struct CollectedAX {
                let index: Int
                let element: AXUIElement
                let title: String
                let frame: CoreRect
                let minimized: Bool
                let fullscreen: Bool
                let isActive: Bool
                let resizable: Bool
                let closable: Bool
                let minimizable: Bool
                let retainedCG: CGWindowID?
            }

            var collected: [CollectedAX] = []
            for (index, axWin) in axWins.enumerated() {
                let role = Self.copyString(axWin, attribute: kAXRoleAttribute as CFString) ?? ""
                let subrole = Self.copyString(axWin, attribute: kAXSubroleAttribute as CFString) ?? ""
                guard role == kAXWindowRole as String,
                      subrole.isEmpty || subrole == kAXStandardWindowSubrole as String
                else { continue }

                let title = Self.copyString(axWin, attribute: kAXTitleAttribute as CFString) ?? ""
                let frame = Self.copyFrame(axWin) ?? CoreRect(x: 0, y: 0, width: 0, height: 0)
                let minimized = Self.copyBool(axWin, attribute: kAXMinimizedAttribute as CFString) ?? false
                let fullscreen = Self.copyBool(axWin, attribute: "AXFullScreen" as CFString) ?? false
                let isActive = focusedEl.map { CFEqual($0, axWin) } ?? false

                var isSizeSettable: DarwinBoolean = false
                AXUIElementIsAttributeSettable(axWin, kAXSizeAttribute as CFString, &isSizeSettable)
                var closeButton: CFTypeRef?
                let hasClose = AXUIElementCopyAttributeValue(axWin, kAXCloseButtonAttribute as CFString, &closeButton) == .success
                var minButton: CFTypeRef?
                let hasMin = AXUIElementCopyAttributeValue(axWin, kAXMinimizeButtonAttribute as CFString, &minButton) == .success

                collected.append(CollectedAX(
                    index: index,
                    element: axWin,
                    title: title,
                    frame: frame,
                    minimized: minimized,
                    fullscreen: fullscreen,
                    isActive: isActive,
                    resizable: isSizeSettable.boolValue,
                    closable: hasClose,
                    minimizable: hasMin,
                    retainedCG: registry.retainedWindowId(for: axWin)
                ))
            }

            let descriptors = collected.map {
                AXWindowDescriptor(
                    localIndex: $0.index,
                    pid: pid,
                    frame: $0.frame,
                    title: $0.title,
                    retainedWindowId: $0.retainedCG
                )
            }
            let matchResults = WindowCandidateMatcher.match(
                axWindows: descriptors,
                cgCandidates: cgByPid[pid] ?? []
            )
            let matchByIndex = Dictionary(uniqueKeysWithValues: matchResults.map { ($0.localIndex, $0) })

            for item in collected {
                let match = matchByIndex[item.index]
                let matchedCG = match?.matchedWindowId
                let id: String
                if let winNum = matchedCG {
                    id = "cg:\(winNum)"
                    nextCGIDs[id] = winNum
                    nextRetained.append((element: item.element, windowId: winNum))
                } else {
                    id = registry.fallbackWindowId(for: item.element)
                }
                nextElements[id] = item.element
                if item.isActive { activeId = id }

                let monitorId = currentMonitors.first(where: { m in
                    let cx = item.frame.x + item.frame.width / 2
                    let cy = item.frame.y + item.frame.height / 2
                    return cx >= m.frame.x && cx < m.frame.x + m.frame.width
                        && cy >= m.frame.y && cy < m.frame.y + m.frame.height
                })?.id ?? currentMonitors.first?.id ?? ""
                let displayName = monitorsById[monitorId]?.name

                result.append(CoreWindowInfo(
                    id: id,
                    pid: UInt32(pid),
                    appName: appName,
                    title: item.title,
                    frame: item.frame,
                    monitorId: monitorId,
                    minimized: item.minimized,
                    maximized: false,
                    active: item.isActive,
                    normal: true,
                    resizable: item.resizable,
                    closable: item.closable,
                    minimizable: item.minimizable,
                    isSelf: false,
                    appId: appBundleId,
                    hidden: appHidden,
                    fullscreen: item.fullscreen,
                    windowKind: "standard",
                    displayName: displayName
                ))
            }
        }

        registry.update(axElements: nextElements, cgWindowIDs: nextCGIDs, retained: nextRetained)
        return CoreWindowSnapshot(
            windows: result,
            monitors: currentMonitors,
            activeWindowId: activeId,
            selfPid: selfPid,
            selfWindowIds: [],
            physicalCoordinates: false
        )
    }

    func apply(plan: CoreWindowCommandPlan) -> String? {
        guard isAccessibilityGranted else {
            return "macOS Accessibility permission is required. Open System Settings → Privacy & Security → Accessibility."
        }
        guard let element = registry.element(forWindowId: plan.windowId) else {
            return "That window is no longer available."
        }

        var pid: pid_t = 0
        AXUIElementGetPid(element, &pid)
        if pid == ProcessInfo.processInfo.processIdentifier {
            return "Keyriven will not target its own windows."
        }

        switch plan.kind {
        case "focus":
            let app = NSRunningApplication(processIdentifier: pid)
            if app?.isHidden == true {
                app?.unhide()
            }
            _ = Self.setBool(element, attribute: kAXMinimizedAttribute as CFString, value: false)
            _ = AXUIElementPerformAction(element, kAXRaiseAction as CFString)
            _ = app?.activate(options: [.activateIgnoringOtherApps])
            return nil
        case "minimize":
            return Self.setBool(element, attribute: kAXMinimizedAttribute as CFString, value: true)
                ? nil
                : "macOS refused to minimize this window."
        case "close":
            var closeButton: CFTypeRef?
            guard AXUIElementCopyAttributeValue(element, kAXCloseButtonAttribute as CFString, &closeButton) == .success,
                  let button = closeButton,
                  CFGetTypeID(button) == AXUIElementGetTypeID()
            else {
                return "This window does not expose a close button."
            }
            let err = AXUIElementPerformAction(unsafeBitCast(button, to: AXUIElement.self), kAXPressAction as CFString)
            return err == .success ? nil : "macOS could not close this window."
        case "maximize":
            if let screen = monitors().first(where: { $0.id == plan.targetMonitorId }) ?? monitors().first {
                if plan.unminimize == true {
                    _ = Self.setBool(element, attribute: kAXMinimizedAttribute as CFString, value: false)
                }
                return Self.applyFrame(element, frame: screen.workArea)
                    ? nil
                    : "macOS could not maximize this window."
            }
            return "Target monitor is unavailable."
        case "move_resize", "restore":
            guard let target = plan.targetFrame else {
                return "No target frame was computed."
            }
            if plan.unminimize == true {
                _ = Self.setBool(element, attribute: kAXMinimizedAttribute as CFString, value: false)
            }
            return Self.applyFrame(element, frame: target)
                ? nil
                : "macOS could not resize or move this window."
        default:
            return "Unsupported window command."
        }
    }

    private static func applyFrame(_ element: AXUIElement, frame: CoreRect) -> Bool {
        var size = CGSize(width: CGFloat(frame.width), height: CGFloat(frame.height))
        var pos = CGPoint(x: CGFloat(frame.x), y: CGFloat(frame.y))
        guard let sizeVal1 = AXValueCreate(.cgSize, &size),
              let posVal = AXValueCreate(.cgPoint, &pos),
              let sizeVal2 = AXValueCreate(.cgSize, &size)
        else { return false }
        // Size -> position -> size handles macOS clamping across mixed-size monitors.
        _ = AXUIElementSetAttributeValue(element, kAXSizeAttribute as CFString, sizeVal1)
        let posErr = AXUIElementSetAttributeValue(element, kAXPositionAttribute as CFString, posVal)
        let sizeErr = AXUIElementSetAttributeValue(element, kAXSizeAttribute as CFString, sizeVal2)
        return posErr == .success || sizeErr == .success
    }

    private static func copyString(_ element: AXUIElement, attribute: CFString) -> String? {
        var value: CFTypeRef?
        guard AXUIElementCopyAttributeValue(element, attribute, &value) == .success else { return nil }
        return value as? String
    }

    private static func copyBool(_ element: AXUIElement, attribute: CFString) -> Bool? {
        var value: CFTypeRef?
        guard AXUIElementCopyAttributeValue(element, attribute, &value) == .success else { return nil }
        return (value as? NSNumber)?.boolValue
    }

    private static func setBool(_ element: AXUIElement, attribute: CFString, value: Bool) -> Bool {
        AXUIElementSetAttributeValue(element, attribute, value as CFBoolean) == .success
    }

    private static func copyFrame(_ element: AXUIElement) -> CoreRect? {
        var posRef: CFTypeRef?
        var sizeRef: CFTypeRef?
        guard AXUIElementCopyAttributeValue(element, kAXPositionAttribute as CFString, &posRef) == .success,
              AXUIElementCopyAttributeValue(element, kAXSizeAttribute as CFString, &sizeRef) == .success,
              let pVal = posRef,
              let sVal = sizeRef,
              CFGetTypeID(pVal) == AXValueGetTypeID(),
              CFGetTypeID(sVal) == AXValueGetTypeID()
        else { return nil }
        var point = CGPoint.zero
        var size = CGSize.zero
        guard AXValueGetValue(unsafeBitCast(pVal, to: AXValue.self), .cgPoint, &point),
              AXValueGetValue(unsafeBitCast(sVal, to: AXValue.self), .cgSize, &size)
        else { return nil }
        return CoreRect(
            x: Int32(point.x.rounded()),
            y: Int32(point.y.rounded()),
            width: Int32(max(0, size.width).rounded()),
            height: Int32(max(0, size.height).rounded())
        )
    }

}

// MARK: - Switcher hold-modifier & lifecycle helpers (pure, unit-testable)

enum SwitcherBeginOutcome: Equatable {
    case open(generation: UInt64, holdMask: NSEvent.ModifierFlags)
    case commitImmediately
}

enum SwitcherEventOutcome: Equatable {
    case ignore
    case commit
    case cancel
}

/// Derives hold modifiers from the actual registered switcher chord and tracks
/// switcher lifecycle generations so fast releases or Esc cancellations never
/// hang the HUD or double-commit.
struct SwitcherLifecycle {
    private(set) var generation: UInt64 = 0
    private(set) var isActive = false
    private(set) var holdMask: NSEvent.ModifierFlags = []

    static func modifierFlags(fromCarbonModifiers raw: UInt32) -> NSEvent.ModifierFlags {
        var flags: NSEvent.ModifierFlags = []
        if raw & UInt32(controlKey) != 0 { flags.insert(.control) }
        if raw & UInt32(optionKey) != 0 { flags.insert(.option) }
        if raw & UInt32(shiftKey) != 0 { flags.insert(.shift) }
        if raw & UInt32(cmdKey) != 0 { flags.insert(.command) }
        return flags
    }

    static func holdMask(forCarbonModifiers raw: UInt32) -> NSEvent.ModifierFlags {
        let all = modifierFlags(fromCarbonModifiers: raw)
        let primary = all.intersection([.control, .option, .command])
        return primary.isEmpty ? all : primary
    }

    static func escapeModifierCombinations(forCarbonModifiers raw: UInt32) -> [UInt32] {
        let mask = holdMask(forCarbonModifiers: raw)
        var base: UInt32 = 0
        if mask.contains(.control) { base |= UInt32(controlKey) }
        if mask.contains(.option) { base |= UInt32(optionKey) }
        if mask.contains(.shift) { base |= UInt32(shiftKey) }
        if mask.contains(.command) { base |= UInt32(cmdKey) }
        guard base != 0 else { return [0] }

        var combos: [UInt32] = []
        for candidate in [base, base | UInt32(shiftKey), 0] where !combos.contains(candidate) {
            combos.append(candidate)
        }
        return combos
    }

    static func isReleased(currentFlags: NSEvent.ModifierFlags, holdMask: NSEvent.ModifierFlags) -> Bool {
        guard !holdMask.isEmpty else { return true }
        return currentFlags.intersection(holdMask) != holdMask
    }

    mutating func begin(carbonModifiers: UInt32, currentFlags: NSEvent.ModifierFlags) -> SwitcherBeginOutcome {
        let mask = Self.holdMask(forCarbonModifiers: carbonModifiers)
        if Self.isReleased(currentFlags: currentFlags, holdMask: mask) {
            _ = deactivate()
            return .commitImmediately
        }
        generation &+= 1
        if generation == 0 { generation = 1 }
        isActive = true
        holdMask = mask
        return .open(generation: generation, holdMask: mask)
    }

    mutating func flagsChanged(generation eventGeneration: UInt64, currentFlags: NSEvent.ModifierFlags) -> SwitcherEventOutcome {
        guard isActive, eventGeneration == generation else { return .ignore }
        guard Self.isReleased(currentFlags: currentFlags, holdMask: holdMask) else { return .ignore }
        _ = deactivate()
        return .commit
    }

    mutating func cancel(generation eventGeneration: UInt64) -> SwitcherEventOutcome {
        guard isActive, eventGeneration == generation else { return .ignore }
        _ = deactivate()
        return .cancel
    }

    mutating func deactivate() -> UInt64 {
        generation &+= 1
        if generation == 0 { generation = 1 }
        isActive = false
        holdMask = []
        return generation
    }
}

// MARK: - Opt-in coordinator with Carbon hotkeys & release-to-activate switcher

final class WindowManagementCoordinator {
    static let hotkeySignature: OSType = 0x4B56_574D // 'KVWM'
    private static let escapeKeyCode: UInt32 = 53

    private let core: KeyrivenCore
    let adapter = MacWindowAdapter()
    let previewProvider = MacWindowPreviewProvider()
    private let hud = WindowSwitcherHUD()
    private var activePreviewGeneration: UInt64 = 0
    private var cachedAdvancedSettings = CoreAdvancedSwitcherSettings()
    private var cachedMonitorCount: Int = 1
    private var handlerRef: EventHandlerRef?
    private var registeredRefs: [UInt32: EventHotKeyRef] = [:]
    private var idToAction: [UInt32: String] = [:]
    private var idToBinding: [UInt32: HotkeyBinding] = [:]
    private var escapeHotKeyRefs: [UInt32: (ref: EventHotKeyRef, generation: UInt64)] = [:]
    private var arrowHotKeyRefs: [UInt32: (ref: EventHotKeyRef, generation: UInt64, direction: String)] = [:]
    private var nextId: UInt32 = 1
    private var launcherHotkeyToken: String?
    private var switcherLifecycle = SwitcherLifecycle()
    private var switcherLocalFlagsMonitor: Any?
    private var switcherGlobalFlagsMonitor: Any?
    private var switcherLocalKeyMonitor: Any?
    private var switcherGlobalKeyMonitor: Any?
    private var switcherReleaseTimer: Timer?
    private(set) var lastPlan: [CorePlannedShortcut] = []
    private(set) var lastCapabilities: CoreCapabilityReport?
    private(set) var lastError: String?

    init(core: KeyrivenCore) {
        self.core = core
        adapter.registry.onAppActivated = { [weak self] pid in
            guard let self = self,
                  let windowId = self.adapter.registry.focusedWindowId(forPid: pid)
            else { return }
            try? self.core.wmObserveFocus(windowId: windowId)
        }
        previewProvider.onInvalidated = { [weak self] in
            guard let self = self else { return }
            self.activePreviewGeneration &+= 1
            if self.activePreviewGeneration == 0 { self.activePreviewGeneration = 1 }
            self.removeSwitcherMonitors()
            _ = self.switcherLifecycle.deactivate()
            _ = try? self.core.wmSwitcher(op: "cancel", reverse: false)
            self.hud.clearAndHide()
        }
        hud.onSelectWindow = { [weak self] id in
            guard let self = self else { return }
            _ = try? self.core.wmSwitcherSelect(windowId: id)
            self.removeSwitcherMonitors()
            _ = self.switcherLifecycle.deactivate()
            self.hud.clearAndHide()
            self.activateSwitcherTarget()
        }
        hud.onCloseWindow = { [weak self] id in
            guard let self = self else { return }
            guard self.switcherLifecycle.isActive else { return }
            _ = self.refreshSnapshot()
            guard let synced = try? self.core.wmSwitcherSync(),
                  synced.active,
                  synced.items.contains(where: { $0.id == id })
            else {
                self.cancelSwitcher()
                return
            }
            guard let plan = try? self.core.wmSwitcherAction(action: "close", windowId: id) else {
                self.cancelSwitcher()
                return
            }
            if let error = self.adapter.apply(plan: plan) {
                self.presentError(error)
            } else {
                _ = self.refreshSnapshot()
                if let view = try? self.core.wmSwitcherSync(), view.active {
                    self.presentSwitcherView(view)
                } else {
                    self.cancelSwitcher()
                }
            }
        }
        hud.onMinimizeWindow = { [weak self] id in
            guard let self = self else { return }
            guard self.switcherLifecycle.isActive else { return }
            _ = self.refreshSnapshot()
            guard let synced = try? self.core.wmSwitcherSync(),
                  synced.active,
                  synced.items.contains(where: { $0.id == id })
            else {
                self.cancelSwitcher()
                return
            }
            guard let plan = try? self.core.wmSwitcherAction(action: "minimize", windowId: id) else {
                self.cancelSwitcher()
                return
            }
            if let error = self.adapter.apply(plan: plan) {
                self.presentError(error)
            } else {
                _ = self.refreshSnapshot()
                if let view = try? self.core.wmSwitcherSync(), view.active {
                    // Advance selection off the minimized window to the next
                    // non-minimized candidate so releasing Option doesn't
                    // immediately undo the minimize.
                    if let next = view.items.first(where: { $0.id != id && !$0.minimized }) {
                        if let updated = try? self.core.wmSwitcherSelect(windowId: next.id), updated.active {
                            self.presentSwitcherView(updated)
                        } else {
                            self.presentSwitcherView(view)
                        }
                    } else {
                        self.cancelSwitcher()
                    }
                } else {
                    self.cancelSwitcher()
                }
            }
        }
    }

    deinit {
        stop()
    }

    func handlesHotKey(signature: OSType, id: UInt32) -> Bool {
        let ids = Set(idToAction.keys)
            .union(escapeHotKeyRefs.keys)
            .union(arrowHotKeyRefs.keys)
        return CarbonHotKeyRouter.shouldHandle(
            expectedSignature: Self.hotkeySignature,
            registeredIDs: ids,
            receivedSignature: signature,
            receivedID: id
        )
    }

    func start(launcherHotkey: HotkeyBinding?) {
        launcherHotkeyToken = launcherHotkey?.token
        adapter.registry.startObservingAppActivation()
        refreshCapabilities()
        applyRegistrations()
    }

    func updateLauncherHotkey(_ binding: HotkeyBinding?) {
        launcherHotkeyToken = binding?.token
        applyRegistrations()
    }

    @discardableResult
    func refreshCapabilities() -> CoreCapabilityReport? {
        let apiAvailable: Bool
        if #available(macOS 14.0, *) {
            apiAvailable = true
        } else {
            apiAvailable = false
        }
        let screenGranted = previewProvider.isScreenRecordingAvailable
        let report = try? core.wmSetCapabilities(
            platform: "macos",
            accessibilityGranted: adapter.isAccessibilityGranted,
            screenRecordingGranted: screenGranted,
            screenCaptureApiAvailable: apiAvailable
        )
        lastCapabilities = report
        return report
    }

    @discardableResult
    func refreshSnapshot() -> CoreWindowSnapshot {
        _ = refreshCapabilities()
        let snap = adapter.snapshot()
        cachedMonitorCount = snap.monitors.count
        _ = try? core.wmSetSnapshot(snap)
        return snap
    }

    func settingsAndDefaults() -> (settings: CoreWindowSettings, defaults: CoreWindowSettings)? {
        guard let result = try? core.wmSettingsGet(platform: "macos") else { return nil }
        return (result.settings, result.defaults)
    }

    func saveSettings(_ settings: CoreWindowSettings) -> Result<[CorePlannedShortcut], Error> {
        do {
            let saved = try core.wmSettingsSet(settings)
            let adv = saved.advancedSwitcher ?? CoreAdvancedSwitcherSettings()
            cachedAdvancedSettings = adv
            previewProvider.cache.setMaxMegabytes(Int(adv.maxPreviewCacheMb))
            if !saved.enabled || !adv.showPreviews {
                previewProvider.clear()
            }
            applyRegistrations()
            return .success(lastPlan)
        } catch {
            return .failure(error)
        }
    }

    func performAction(windowId: String?, action: String) -> String? {
        _ = refreshSnapshot()
        guard let caps = lastCapabilities else {
            return "Window-management capabilities are unavailable."
        }
        if caps.operations.first(where: { $0.op == "enumerate" })?.status == "permission_required" {
            return caps.setupGuidance
        }
        do {
            let plan = try core.wmPlanAction(windowId: windowId, action: action)
            if let error = adapter.apply(plan: plan) {
                lastError = error
                return error
            }
            lastError = nil
            return nil
        } catch {
            lastError = error.localizedDescription
            return error.localizedDescription
        }
    }

    func applyRegistrations() {
        unregisterAllHotkeys()
        guard let data = settingsAndDefaults() else { return }
        let systemHotkeys = HotkeyPlanner.enabledSystemHotkeys()
        let occupied = systemHotkeys.compactMap { chord -> CoreOccupiedShortcut? in
            let def = HotkeyPlanner.keyDefinition(forKeyCode: chord.keyCode)
            let token = HotkeyPlanner.tokenString(modifiers: chord.modifiers, keyToken: def.token)
            return CoreOccupiedShortcut(chord: token, source: "macOS system shortcut")
        }
        let plan = (try? core.wmPlanShortcuts(
            platform: "macos",
            launcherHotkey: launcherHotkeyToken,
            occupied: occupied
        )) ?? []
        var mutablePlan = plan
        guard data.settings.enabled else {
            cachedAdvancedSettings = data.settings.advancedSwitcher ?? CoreAdvancedSwitcherSettings()
            previewProvider.clear()
            lastPlan = mutablePlan
            return
        }
        cachedAdvancedSettings = data.settings.advancedSwitcher ?? CoreAdvancedSwitcherSettings()
        previewProvider.cache.setMaxMegabytes(Int(cachedAdvancedSettings.maxPreviewCacheMb))
        installHandlerIfNeeded()
        for index in mutablePlan.indices {
            guard mutablePlan[index].status == "ready",
                  let binding = HotkeyPlanner.parse(mutablePlan[index].binding)
            else { continue }
            let id = allocateHotKeyID()
            let hotKeyID = EventHotKeyID(signature: Self.hotkeySignature, id: id)
            var ref: EventHotKeyRef?
            let status = RegisterEventHotKey(
                binding.keyCode,
                binding.modifiers,
                hotKeyID,
                GetApplicationEventTarget(),
                0,
                &ref
            )
            if status == noErr, let ref = ref {
                registeredRefs[id] = ref
                idToAction[id] = mutablePlan[index].action
                idToBinding[id] = binding
            } else {
                mutablePlan[index].status = "conflict"
                mutablePlan[index].conflictReason = "Already registered by another application."
            }
        }
        lastPlan = mutablePlan
    }

    func stop() {
        cancelSwitcher()
        adapter.registry.stopObservingAppActivation()
        previewProvider.clear()
        unregisterAllHotkeys()
        if let handler = handlerRef {
            RemoveEventHandler(handler)
            handlerRef = nil
        }
    }

    private func allocateHotKeyID() -> UInt32 {
        let id = nextId
        nextId &+= 1
        if nextId == 0 {
            nextId = 1
        }
        return id
    }

    private func unregisterAllHotkeys() {
        for ref in registeredRefs.values {
            UnregisterEventHotKey(ref)
        }
        registeredRefs.removeAll()
        idToAction.removeAll()
        idToBinding.removeAll()
        unregisterEscapeHotKeys()
    }

    private func registerEscapeHotKeys(forCarbonModifiers raw: UInt32, generation: UInt64) {
        unregisterEscapeHotKeys()
        guard handlerRef != nil else { return }
        for mods in SwitcherLifecycle.escapeModifierCombinations(forCarbonModifiers: raw) {
            let id = allocateHotKeyID()
            let hotKeyID = EventHotKeyID(signature: Self.hotkeySignature, id: id)
            var ref: EventHotKeyRef?
            let status = RegisterEventHotKey(
                Self.escapeKeyCode,
                mods,
                hotKeyID,
                GetApplicationEventTarget(),
                0,
                &ref
            )
            if status == noErr, let ref = ref {
                escapeHotKeyRefs[id] = (ref: ref, generation: generation)
            }
        }
    }

    private func unregisterEscapeHotKeys() {
        for entry in escapeHotKeyRefs.values {
            UnregisterEventHotKey(entry.ref)
        }
        escapeHotKeyRefs.removeAll()
    }

    private func registerArrowHotKeys(forCarbonModifiers raw: UInt32, generation: UInt64) {
        unregisterArrowHotKeys()
        guard handlerRef != nil else { return }
        // Derive the primary hold mask (strip Shift) so releasing Shift while
        // still holding e.g. Option after a reverse-start keeps arrow hotkeys
        // intercepted instead of leaking to the foreground app.
        let primaryHold = raw & UInt32(cmdKey | optionKey | controlKey)
        let holdMods = primaryHold != 0 ? primaryHold : (raw & UInt32(shiftKey))
        guard holdMods != 0 else { return }
        var modCombos: [UInt32] = [holdMods]
        let withShift = holdMods | UInt32(shiftKey)
        if withShift != holdMods {
            modCombos.append(withShift)
        }
        let arrows: [(keyCode: UInt32, direction: String)] = [
            (123, "left"),
            (124, "right"),
            (125, "down"),
            (126, "up"),
        ]
        for arrow in arrows {
            for mods in modCombos {
                let id = allocateHotKeyID()
                let hotKeyID = EventHotKeyID(signature: Self.hotkeySignature, id: id)
                var ref: EventHotKeyRef?
                let status = RegisterEventHotKey(
                    arrow.keyCode,
                    mods,
                    hotKeyID,
                    GetApplicationEventTarget(),
                    0,
                    &ref
                )
                if status == noErr, let ref = ref {
                    arrowHotKeyRefs[id] = (ref: ref, generation: generation, direction: arrow.direction)
                }
            }
        }
    }

    private func unregisterArrowHotKeys() {
        for entry in arrowHotKeyRefs.values {
            UnregisterEventHotKey(entry.ref)
        }
        arrowHotKeyRefs.removeAll()
    }

    private func installHandlerIfNeeded() {
        guard handlerRef == nil else { return }
        var spec = EventTypeSpec(
            eventClass: OSType(kEventClassKeyboard),
            eventKind: UInt32(kEventHotKeyPressed)
        )
        let userData = Unmanaged.passUnretained(self).toOpaque()
        var ref: EventHandlerRef?
        let status = InstallEventHandler(
            GetApplicationEventTarget(),
            wmHotKeyCallback,
            1,
            &spec,
            userData,
            &ref
        )
        if status == noErr {
            handlerRef = ref
        }
    }

    fileprivate func handleHotKey(id: UInt32) -> Bool {
        if let esc = escapeHotKeyRefs[id] {
            let gen = esc.generation
            if Thread.isMainThread {
                cancelSwitcher(expectedGeneration: gen)
            } else {
                DispatchQueue.main.async { [weak self] in
                    self?.cancelSwitcher(expectedGeneration: gen)
                }
            }
            return true
        }
        if let arrow = arrowHotKeyRefs[id] {
            let gen = arrow.generation
            let dir = arrow.direction
            DispatchQueue.main.async { [weak self] in
                guard let self = self,
                      self.switcherLifecycle.isActive,
                      self.switcherLifecycle.generation == gen
                else { return }
                if let view = try? self.core.wmSwitcherNavigate(direction: dir, columns: max(1, self.hud.columnCount)),
                   view.active
                {
                    self.presentSwitcherView(view)
                }
            }
            return true
        }
        guard let action = idToAction[id] else { return false }
        let binding = idToBinding[id]
        DispatchQueue.main.async { [weak self] in
            guard let self = self else { return }
            switch action {
            case "switcher_next":
                self.advanceSwitcher(reverse: false, binding: binding)
            case "switcher_prev":
                self.advanceSwitcher(reverse: true, binding: binding)
            default:
                if let error = self.performAction(windowId: nil, action: action) {
                    self.presentError(error)
                }
            }
        }
        return true
    }

    private static func currentSessionFlags() -> NSEvent.ModifierFlags {
        let cgFlags = CGEventSource.flagsState(.combinedSessionState)
        var flags: NSEvent.ModifierFlags = []
        if cgFlags.contains(.maskControl) { flags.insert(.control) }
        if cgFlags.contains(.maskAlternate) { flags.insert(.option) }
        if cgFlags.contains(.maskShift) { flags.insert(.shift) }
        if cgFlags.contains(.maskCommand) { flags.insert(.command) }
        return flags
    }

    private func advanceSwitcher(reverse: Bool, binding: HotkeyBinding?) {
        let wasActive = switcherLifecycle.isActive
        _ = refreshSnapshot()
        if wasActive && !switcherLifecycle.isActive {
            // Session was invalidated (e.g., permission loss or lock) during refresh.
            return
        }
        if let caps = lastCapabilities,
           caps.operations.first(where: { $0.op == "mru_switcher" })?.status != "supported"
        {
            cancelSwitcher()
            presentError(caps.setupGuidance)
            return
        }
        let op = wasActive ? "step" : "begin"
        guard let res = try? core.wmSwitcher(op: op, reverse: reverse),
              let view = res.view,
              view.active
        else {
            cancelSwitcher()
            return
        }
        if !wasActive {
            activePreviewGeneration = previewProvider.beginSessionGeneration()
            let carbonMods = binding?.modifiers ?? UInt32(optionKey)
            let liveFlags = Self.currentSessionFlags()
            switch switcherLifecycle.begin(carbonModifiers: carbonMods, currentFlags: liveFlags) {
            case .commitImmediately:
                // User already released the chord modifier before the main-queue
                // callback ran: activate immediately instead of hanging the HUD.
                activateSwitcherTarget()
                return
            case .open(let generation, _):
                installSwitcherMonitors(generation: generation, carbonModifiers: carbonMods)
            }
        }
        presentSwitcherView(view)
    }

    private func presentSwitcherView(_ view: CoreSwitcherView) {
        let adv = cachedAdvancedSettings
        let mode = SwitcherLayoutMode(raw: adv.layout)
        var appIcons: [String: NSImage] = [:]
        var thumbnails: [String: NSImage] = [:]
        let allowPreviews = adv.showPreviews && previewProvider.isScreenRecordingAvailable
        for item in view.items {
            appIcons[item.id] = previewProvider.appIcon(for: item)
            if allowPreviews, let cached = previewProvider.cachedPreview(forKey: item.id) {
                thumbnails[item.id] = cached
            }
        }
        hud.show(
            view: view,
            layoutMode: mode,
            showDisplayBadges: adv.showDisplayBadges,
            monitorCount: cachedMonitorCount,
            showDelayMs: adv.showDelayMs,
            thumbnails: thumbnails,
            appIcons: appIcons
        )
        if allowPreviews {
            let gen = activePreviewGeneration
            var cgMap: [String: CGWindowID] = [:]
            for item in view.items {
                if let cgId = adapter.registry.cgWindowID(forWindowId: item.id) {
                    cgMap[item.id] = cgId
                }
            }
            previewProvider.requestPreviews(
                for: view.items,
                cgWindowIDs: cgMap,
                generation: gen
            ) { [weak self] windowId, image in
                guard let self = self, self.switcherLifecycle.isActive, self.activePreviewGeneration == gen else {
                    return
                }
                self.hud.updateThumbnail(image, forWindowId: windowId)
            }
        }
    }

    private func installSwitcherMonitors(generation: UInt64, carbonModifiers: UInt32) {
        removeSwitcherMonitors()
        // Register chorded Escape and arrow hotkeys only while the HUD is open
        // so presses do not leak to the foreground application. Every callback
        // is guarded by `generation` so stale queued events are ignored.
        registerEscapeHotKeys(forCarbonModifiers: carbonModifiers, generation: generation)
        registerArrowHotKeys(forCarbonModifiers: carbonModifiers, generation: generation)
        switcherLocalFlagsMonitor = NSEvent.addLocalMonitorForEvents(matching: .flagsChanged) { [weak self] event in
            self?.handleSwitcherFlagsChanged(generation: generation, flags: event.modifierFlags)
            return event
        }
        switcherGlobalFlagsMonitor = NSEvent.addGlobalMonitorForEvents(matching: .flagsChanged) { [weak self] event in
            self?.handleSwitcherFlagsChanged(generation: generation, flags: event.modifierFlags)
        }
        switcherLocalKeyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self = self,
                  self.switcherLifecycle.isActive,
                  self.switcherLifecycle.generation == generation
            else { return event }
            if event.keyCode == 53 {
                self.cancelSwitcher(expectedGeneration: generation)
                return nil
            }
            if self.handleSwitcherArrowKey(keyCode: event.keyCode, generation: generation) {
                return nil
            }
            return event
        }
        switcherGlobalKeyMonitor = NSEvent.addGlobalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self = self,
                  self.switcherLifecycle.isActive,
                  self.switcherLifecycle.generation == generation
            else { return }
            if event.keyCode == 53 {
                self.cancelSwitcher(expectedGeneration: generation)
            } else {
                _ = self.handleSwitcherArrowKey(keyCode: event.keyCode, generation: generation)
            }
        }
        let timer = Timer(timeInterval: 0.04, repeats: true) { [weak self] _ in
            guard let self = self else { return }
            self.handleSwitcherFlagsChanged(
                generation: generation,
                flags: Self.currentSessionFlags()
            )
        }
        RunLoop.main.add(timer, forMode: .common)
        switcherReleaseTimer = timer
    }

    private func handleSwitcherArrowKey(keyCode: UInt16, generation: UInt64) -> Bool {
        guard switcherLifecycle.isActive, switcherLifecycle.generation == generation else {
            return false
        }
        let direction: String
        switch keyCode {
        case 123: direction = "left"
        case 124: direction = "right"
        case 125: direction = "down"
        case 126: direction = "up"
        default: return false
        }
        if let view = try? core.wmSwitcherNavigate(direction: direction, columns: max(1, hud.columnCount)),
           view.active
        {
            presentSwitcherView(view)
        }
        return true
    }

    private func removeSwitcherMonitors() {
        unregisterEscapeHotKeys()
        unregisterArrowHotKeys()
        switcherReleaseTimer?.invalidate()
        switcherReleaseTimer = nil
        if let m = switcherLocalFlagsMonitor { NSEvent.removeMonitor(m); switcherLocalFlagsMonitor = nil }
        if let m = switcherGlobalFlagsMonitor { NSEvent.removeMonitor(m); switcherGlobalFlagsMonitor = nil }
        if let m = switcherLocalKeyMonitor { NSEvent.removeMonitor(m); switcherLocalKeyMonitor = nil }
        if let m = switcherGlobalKeyMonitor { NSEvent.removeMonitor(m); switcherGlobalKeyMonitor = nil }
    }

    private func handleSwitcherFlagsChanged(generation: UInt64, flags: NSEvent.ModifierFlags) {
        let outcome = switcherLifecycle.flagsChanged(
            generation: generation,
            currentFlags: flags.intersection(.deviceIndependentFlagsMask)
        )
        guard outcome == .commit else { return }
        removeSwitcherMonitors()
        hud.hide()
        activateSwitcherTarget()
    }

    private func activateSwitcherTarget() {
        defer {
            hud.clearAndHide()
            previewProvider.clear()
        }
        _ = refreshSnapshot()
        guard let res = try? core.wmSwitcher(op: "release"),
              let decision = res.decision
        else { return }
        if decision.status == "activate", let id = decision.windowId {
            let plan = CoreWindowCommandPlan(
                kind: "focus",
                windowId: id,
                targetFrame: nil,
                targetMonitorId: nil,
                targetScale: nil,
                unmaximize: nil,
                unminimize: nil
            )
            if let error = adapter.apply(plan: plan) {
                presentError(error)
            }
        }
    }

    func cancelSwitcher(expectedGeneration: UInt64? = nil) {
        if let expected = expectedGeneration {
            guard switcherLifecycle.cancel(generation: expected) == .cancel else { return }
        } else {
            _ = switcherLifecycle.deactivate()
        }
        removeSwitcherMonitors()
        hud.clearAndHide()
        _ = try? core.wmSwitcher(op: "cancel")
        previewProvider.clear()
    }

    private func presentError(_ message: String) {
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "Window Management"
        alert.informativeText = message
        alert.addButton(withTitle: "OK")
        alert.runModal()
    }
}

private let wmHotKeyCallback: EventHandlerUPP = { _, event, userData in
    guard let event = event,
          let userData = userData,
          Int(GetEventKind(event)) == kEventHotKeyPressed
    else {
        return OSStatus(eventNotHandledErr)
    }
    var hotKeyID = EventHotKeyID()
    let status = GetEventParameter(
        event,
        EventParamName(kEventParamDirectObject),
        EventParamType(typeEventHotKeyID),
        nil,
        MemoryLayout<EventHotKeyID>.size,
        nil,
        &hotKeyID
    )
    guard status == noErr else { return OSStatus(eventNotHandledErr) }
    let coordinator = Unmanaged<WindowManagementCoordinator>.fromOpaque(userData).takeUnretainedValue()
    guard coordinator.handlesHotKey(signature: hotKeyID.signature, id: hotKeyID.id) else {
        return OSStatus(eventNotHandledErr)
    }
    return coordinator.handleHotKey(id: hotKeyID.id) ? noErr : OSStatus(eventNotHandledErr)
}

// MARK: - Window Management settings window (opt-in, editable shortcuts)

final class WindowManagementSettingsWindowController: NSWindowController, NSWindowDelegate {
    private let coordinator: WindowManagementCoordinator
    private let enabledCheckbox = NSButton(checkboxWithTitle: "Enable optional window management and global shortcuts", target: nil, action: nil)
    private let minimizedCheckbox = NSButton(checkboxWithTitle: "Include minimized windows in MRU switcher", target: nil, action: nil)
    private let includeHiddenCheckbox = NSButton(checkboxWithTitle: "Include hidden apps in switcher", target: nil, action: nil)
    private let includeFullscreenCheckbox = NSButton(checkboxWithTitle: "Include fullscreen windows in switcher", target: nil, action: nil)
    private let showPreviewsCheckbox = NSButton(checkboxWithTitle: "Show live per-window thumbnails (memory-only, macOS 14+)", target: nil, action: nil)
    private let showDisplayBadgesCheckbox = NSButton(checkboxWithTitle: "Show display badges when multiple monitors are connected", target: nil, action: nil)
    private let layoutPopup = NSPopUpButton()
    private let delayPopup = NSPopUpButton()
    private let screenRecordingLabel = NSTextField(wrappingLabelWithString: "")
    private let permissionLabel = NSTextField(wrappingLabelWithString: "")
    private let statusLabel = NSTextField(wrappingLabelWithString: "")
    private let shortcutsStack = NSStackView()
    private var shortcutFields: [String: NSTextField] = [:]
    private var conflictLabels: [String: NSTextField] = [:]
    private var currentDefaults: [String: String] = [:]
    private var currentAdvanced = CoreAdvancedSwitcherSettings()

    init(coordinator: WindowManagementCoordinator) {
        self.coordinator = coordinator
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 640, height: 740),
            styleMask: [.titled, .closable, .resizable],
            backing: .buffered,
            defer: false
        )
        window.title = "Window Management Settings"
        window.isReleasedWhenClosed = false
        super.init(window: window)
        window.delegate = self
        buildUI()
        reload()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    private func buildUI() {
        guard let content = window?.contentView else { return }
        let heading = NSTextField(labelWithString: "Window Management (optional)")
        heading.translatesAutoresizingMaskIntoConstraints = false
        heading.font = NSFont.systemFont(ofSize: 16, weight: .semibold)
        content.addSubview(heading)

        enabledCheckbox.translatesAutoresizingMaskIntoConstraints = false
        content.addSubview(enabledCheckbox)
        minimizedCheckbox.translatesAutoresizingMaskIntoConstraints = false
        content.addSubview(minimizedCheckbox)
        includeHiddenCheckbox.translatesAutoresizingMaskIntoConstraints = false
        content.addSubview(includeHiddenCheckbox)
        includeFullscreenCheckbox.translatesAutoresizingMaskIntoConstraints = false
        content.addSubview(includeFullscreenCheckbox)
        showPreviewsCheckbox.translatesAutoresizingMaskIntoConstraints = false
        content.addSubview(showPreviewsCheckbox)
        showDisplayBadgesCheckbox.translatesAutoresizingMaskIntoConstraints = false
        content.addSubview(showDisplayBadgesCheckbox)

        let layoutLabel = NSTextField(labelWithString: "Switcher layout:")
        layoutLabel.translatesAutoresizingMaskIntoConstraints = false
        layoutLabel.font = NSFont.systemFont(ofSize: 12, weight: .medium)
        content.addSubview(layoutLabel)

        layoutPopup.translatesAutoresizingMaskIntoConstraints = false
        layoutPopup.addItems(withTitles: ["Grid", "Strip", "List"])
        content.addSubview(layoutPopup)

        let delayLabel = NSTextField(labelWithString: "Show delay:")
        delayLabel.translatesAutoresizingMaskIntoConstraints = false
        delayLabel.font = NSFont.systemFont(ofSize: 12, weight: .medium)
        content.addSubview(delayLabel)

        delayPopup.translatesAutoresizingMaskIntoConstraints = false
        delayPopup.addItems(withTitles: ["0 ms", "80 ms", "150 ms", "250 ms"])
        content.addSubview(delayPopup)

        permissionLabel.translatesAutoresizingMaskIntoConstraints = false
        permissionLabel.font = NSFont.systemFont(ofSize: 12)
        permissionLabel.textColor = .secondaryLabelColor
        content.addSubview(permissionLabel)

        let requestBtn = NSButton(title: "Request Accessibility…", target: self, action: #selector(requestPermission(_:)))
        requestBtn.translatesAutoresizingMaskIntoConstraints = false
        let openSettingsBtn = NSButton(title: "Open Accessibility Settings…", target: self, action: #selector(openSystemSettings(_:)))
        openSettingsBtn.translatesAutoresizingMaskIntoConstraints = false
        content.addSubview(requestBtn)
        content.addSubview(openSettingsBtn)

        screenRecordingLabel.translatesAutoresizingMaskIntoConstraints = false
        screenRecordingLabel.font = NSFont.systemFont(ofSize: 12)
        screenRecordingLabel.textColor = .secondaryLabelColor
        content.addSubview(screenRecordingLabel)

        let requestScreenBtn = NSButton(title: "Grant Screen Recording…", target: self, action: #selector(requestScreenRecording(_:)))
        requestScreenBtn.translatesAutoresizingMaskIntoConstraints = false
        let openScreenBtn = NSButton(title: "Open Screen Recording…", target: self, action: #selector(openScreenRecordingSettings(_:)))
        openScreenBtn.translatesAutoresizingMaskIntoConstraints = false
        content.addSubview(requestScreenBtn)
        content.addSubview(openScreenBtn)

        let hint = NSTextField(wrappingLabelWithString: "Per-action shortcuts (default Option+Tab; leave blank to unbind). Cmd+Tab, Cmd+Space and occupied shortcuts are never stolen.")
        hint.translatesAutoresizingMaskIntoConstraints = false
        hint.font = NSFont.systemFont(ofSize: 11.5)
        hint.textColor = .secondaryLabelColor
        content.addSubview(hint)

        let scroll = NSScrollView()
        scroll.translatesAutoresizingMaskIntoConstraints = false
        scroll.hasVerticalScroller = true
        scroll.borderType = .bezelBorder
        shortcutsStack.orientation = .vertical
        shortcutsStack.alignment = .leading
        shortcutsStack.spacing = 8
        shortcutsStack.edgeInsets = NSEdgeInsets(top: 10, left: 10, bottom: 10, right: 10)
        shortcutsStack.translatesAutoresizingMaskIntoConstraints = false
        scroll.documentView = shortcutsStack
        content.addSubview(scroll)

        statusLabel.translatesAutoresizingMaskIntoConstraints = false
        statusLabel.font = NSFont.systemFont(ofSize: 12)
        statusLabel.textColor = .secondaryLabelColor
        content.addSubview(statusLabel)

        let resetBtn = NSButton(title: "Reset Defaults", target: self, action: #selector(resetDefaults(_:)))
        resetBtn.translatesAutoresizingMaskIntoConstraints = false
        let saveBtn = NSButton(title: "Save & Apply", target: self, action: #selector(save(_:)))
        saveBtn.translatesAutoresizingMaskIntoConstraints = false
        saveBtn.keyEquivalent = "\r"
        content.addSubview(resetBtn)
        content.addSubview(saveBtn)

        NSLayoutConstraint.activate([
            heading.topAnchor.constraint(equalTo: content.topAnchor, constant: 18),
            heading.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 20),
            enabledCheckbox.topAnchor.constraint(equalTo: heading.bottomAnchor, constant: 10),
            enabledCheckbox.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            minimizedCheckbox.topAnchor.constraint(equalTo: enabledCheckbox.bottomAnchor, constant: 5),
            minimizedCheckbox.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            includeHiddenCheckbox.topAnchor.constraint(equalTo: minimizedCheckbox.bottomAnchor, constant: 5),
            includeHiddenCheckbox.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            includeFullscreenCheckbox.topAnchor.constraint(equalTo: includeHiddenCheckbox.bottomAnchor, constant: 5),
            includeFullscreenCheckbox.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            showPreviewsCheckbox.topAnchor.constraint(equalTo: includeFullscreenCheckbox.bottomAnchor, constant: 8),
            showPreviewsCheckbox.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            showDisplayBadgesCheckbox.topAnchor.constraint(equalTo: showPreviewsCheckbox.bottomAnchor, constant: 5),
            showDisplayBadgesCheckbox.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            layoutLabel.topAnchor.constraint(equalTo: showDisplayBadgesCheckbox.bottomAnchor, constant: 10),
            layoutLabel.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            layoutPopup.centerYAnchor.constraint(equalTo: layoutLabel.centerYAnchor),
            layoutPopup.leadingAnchor.constraint(equalTo: layoutLabel.trailingAnchor, constant: 8),
            delayLabel.centerYAnchor.constraint(equalTo: layoutLabel.centerYAnchor),
            delayLabel.leadingAnchor.constraint(equalTo: layoutPopup.trailingAnchor, constant: 20),
            delayPopup.centerYAnchor.constraint(equalTo: layoutLabel.centerYAnchor),
            delayPopup.leadingAnchor.constraint(equalTo: delayLabel.trailingAnchor, constant: 8),
            permissionLabel.topAnchor.constraint(equalTo: layoutPopup.bottomAnchor, constant: 12),
            permissionLabel.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            permissionLabel.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -20),
            requestBtn.topAnchor.constraint(equalTo: permissionLabel.bottomAnchor, constant: 6),
            requestBtn.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            openSettingsBtn.centerYAnchor.constraint(equalTo: requestBtn.centerYAnchor),
            openSettingsBtn.leadingAnchor.constraint(equalTo: requestBtn.trailingAnchor, constant: 8),
            screenRecordingLabel.topAnchor.constraint(equalTo: requestBtn.bottomAnchor, constant: 10),
            screenRecordingLabel.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            screenRecordingLabel.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -20),
            requestScreenBtn.topAnchor.constraint(equalTo: screenRecordingLabel.bottomAnchor, constant: 6),
            requestScreenBtn.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            openScreenBtn.centerYAnchor.constraint(equalTo: requestScreenBtn.centerYAnchor),
            openScreenBtn.leadingAnchor.constraint(equalTo: requestScreenBtn.trailingAnchor, constant: 8),
            hint.topAnchor.constraint(equalTo: requestScreenBtn.bottomAnchor, constant: 12),
            hint.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            hint.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -20),
            scroll.topAnchor.constraint(equalTo: hint.bottomAnchor, constant: 8),
            scroll.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -20),
            scroll.bottomAnchor.constraint(equalTo: statusLabel.topAnchor, constant: -10),
            statusLabel.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            statusLabel.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -20),
            statusLabel.bottomAnchor.constraint(equalTo: saveBtn.topAnchor, constant: -12),
            resetBtn.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            resetBtn.bottomAnchor.constraint(equalTo: content.bottomAnchor, constant: -18),
            saveBtn.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -20),
            saveBtn.centerYAnchor.constraint(equalTo: resetBtn.centerYAnchor),
        ])
    }

    func present() {
        reload()
        window?.center()
        showWindow(nil)
        window?.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    private func reload() {
        let caps = coordinator.refreshCapabilities()
        permissionLabel.stringValue = caps.map { "Accessibility: \($0.summary)" } ?? "Accessibility status unavailable."
        if #available(macOS 14.0, *) {
            screenRecordingLabel.stringValue = coordinator.previewProvider.isScreenRecordingAvailable
                ? "Screen Recording: Granted (live memory-only per-window thumbnails active)."
                : "Screen Recording: Not granted (optional — switcher uses crisp app icons until granted)."
        } else {
            screenRecordingLabel.stringValue = "Screen Recording: Requires macOS 14+ (icons-only fallback active)."
        }
        guard let loaded = coordinator.settingsAndDefaults() else { return }
        currentDefaults = loaded.defaults.shortcuts
        currentAdvanced = loaded.settings.advancedSwitcher ?? CoreAdvancedSwitcherSettings()
        enabledCheckbox.state = loaded.settings.enabled ? .on : .off
        minimizedCheckbox.state = loaded.settings.includeMinimizedInSwitcher ? .on : .off
        includeHiddenCheckbox.state = currentAdvanced.includeHidden ? .on : .off
        includeFullscreenCheckbox.state = currentAdvanced.includeFullscreen ? .on : .off
        showPreviewsCheckbox.state = currentAdvanced.showPreviews ? .on : .off
        showDisplayBadgesCheckbox.state = currentAdvanced.showDisplayBadges ? .on : .off
        switch currentAdvanced.layout.lowercased() {
        case "strip": layoutPopup.selectItem(at: 1)
        case "list": layoutPopup.selectItem(at: 2)
        default: layoutPopup.selectItem(at: 0)
        }
        switch currentAdvanced.showDelayMs {
        case 0: delayPopup.selectItem(at: 0)
        case 150: delayPopup.selectItem(at: 2)
        case 250...: delayPopup.selectItem(at: 3)
        default: delayPopup.selectItem(at: 1)
        }

        coordinator.applyRegistrations()
        for sub in shortcutsStack.arrangedSubviews {
            shortcutsStack.removeArrangedSubview(sub)
            sub.removeFromSuperview()
        }
        shortcutFields.removeAll()
        conflictLabels.removeAll()

        for item in coordinator.lastPlan {
            let row = NSView()
            row.translatesAutoresizingMaskIntoConstraints = false
            let label = NSTextField(labelWithString: item.label)
            label.translatesAutoresizingMaskIntoConstraints = false
            label.font = NSFont.systemFont(ofSize: 12.5, weight: .medium)
            let field = NSTextField(string: loaded.settings.shortcuts[item.action] ?? "")
            field.translatesAutoresizingMaskIntoConstraints = false
            field.placeholderString = "Unbound"
            field.setAccessibilityLabel("\(item.label) shortcut")
            let badgeText: String
            if let reason = item.conflictReason {
                badgeText = "Conflict: \(reason)"
            } else {
                badgeText = item.status == "ready" ? "Active (\(item.display))" : item.status.capitalized
            }
            let badge = NSTextField(labelWithString: badgeText)
            badge.translatesAutoresizingMaskIntoConstraints = false
            badge.font = NSFont.systemFont(ofSize: 11)
            badge.textColor = item.status == "conflict" ? .systemRed : .secondaryLabelColor
            row.addSubview(label)
            row.addSubview(field)
            row.addSubview(badge)
            NSLayoutConstraint.activate([
                row.widthAnchor.constraint(equalToConstant: 540),
                label.leadingAnchor.constraint(equalTo: row.leadingAnchor),
                label.centerYAnchor.constraint(equalTo: field.centerYAnchor),
                label.widthAnchor.constraint(equalToConstant: 190),
                field.leadingAnchor.constraint(equalTo: label.trailingAnchor, constant: 8),
                field.topAnchor.constraint(equalTo: row.topAnchor),
                field.widthAnchor.constraint(equalToConstant: 160),
                badge.topAnchor.constraint(equalTo: field.bottomAnchor, constant: 2),
                badge.leadingAnchor.constraint(equalTo: field.leadingAnchor),
                badge.trailingAnchor.constraint(lessThanOrEqualTo: row.trailingAnchor),
                badge.bottomAnchor.constraint(equalTo: row.bottomAnchor),
            ])
            shortcutsStack.addArrangedSubview(row)
            shortcutFields[item.action] = field
            conflictLabels[item.action] = badge
        }
    }

    @objc private func requestPermission(_ sender: Any?) {
        _ = coordinator.adapter.requestAccessibilityPrompt()
        reload()
    }

    @objc private func openSystemSettings(_ sender: Any?) {
        coordinator.adapter.openAccessibilitySettings()
    }

    @objc private func requestScreenRecording(_ sender: Any?) {
        _ = coordinator.previewProvider.requestScreenRecordingAccess()
        reload()
    }

    @objc private func openScreenRecordingSettings(_ sender: Any?) {
        coordinator.previewProvider.openScreenRecordingSettings()
    }

    @objc private func resetDefaults(_ sender: Any?) {
        for (action, field) in shortcutFields {
            field.stringValue = currentDefaults[action] ?? ""
        }
        statusLabel.stringValue = "Loaded defaults. Click Save & Apply to persist."
        statusLabel.textColor = .secondaryLabelColor
    }

    @objc private func save(_ sender: Any?) {
        var map: [String: String] = [:]
        for (action, field) in shortcutFields {
            map[action] = field.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        let selectedLayout: String
        switch layoutPopup.indexOfSelectedItem {
        case 1: selectedLayout = "strip"
        case 2: selectedLayout = "list"
        default: selectedLayout = "grid"
        }
        let selectedDelay: UInt32
        switch delayPopup.indexOfSelectedItem {
        case 0: selectedDelay = 0
        case 2: selectedDelay = 150
        case 3: selectedDelay = 250
        default: selectedDelay = 80
        }
        let advanced = CoreAdvancedSwitcherSettings(
            layout: selectedLayout,
            showPreviews: showPreviewsCheckbox.state == .on,
            showDisplayBadges: showDisplayBadgesCheckbox.state == .on,
            showDelayMs: selectedDelay,
            includeHidden: includeHiddenCheckbox.state == .on,
            includeFullscreen: includeFullscreenCheckbox.state == .on,
            excludedApps: currentAdvanced.excludedApps,
            maxPreviewCacheMb: currentAdvanced.maxPreviewCacheMb,
            optInAltTabLinux: currentAdvanced.optInAltTabLinux
        )
        let settings = CoreWindowSettings(
            enabled: enabledCheckbox.state == .on,
            shortcuts: map,
            includeMinimizedInSwitcher: minimizedCheckbox.state == .on,
            advancedSwitcher: advanced
        )
        switch coordinator.saveSettings(settings) {
        case .success(let plan):
            let conflicts = plan.filter { $0.status == "conflict" }.count
            if conflicts > 0 {
                statusLabel.stringValue = "Saved. \(conflicts) shortcut(s) skipped due to conflict — existing shortcuts preserved."
                statusLabel.textColor = .systemOrange
            } else {
                statusLabel.stringValue = settings.enabled
                    ? "Saved and applied opt-in window management shortcuts."
                    : "Saved. Window management is off."
                statusLabel.textColor = .secondaryLabelColor
            }
            reload()
        case .failure(let error):
            statusLabel.stringValue = error.localizedDescription
            statusLabel.textColor = .systemRed
        }
    }
}
