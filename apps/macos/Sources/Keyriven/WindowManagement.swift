import AppKit
import ApplicationServices
import Carbon.HIToolbox
import KeyrivenBridge

// MARK: - macOS Accessibility window adapter

/// Native macOS window adapter using Accessibility (`AXUIElement`) and
/// `CGWindowListCopyWindowInfo`. Never uses private APIs, Screen Recording, or
/// event taps. Window titles stay in transient memory only.
final class MacWindowAdapter {
    private var axElements: [String: AXUIElement] = [:]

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
            axElements.removeAll()
            return CoreWindowSnapshot(
                windows: [],
                monitors: currentMonitors,
                activeWindowId: nil,
                selfPid: selfPid,
                selfWindowIds: [],
                physicalCoordinates: false
            )
        }

        var nextElements: [String: AXUIElement] = [:]
        var result: [CoreWindowInfo] = []
        var activeId: String?

        // Gather z-order / frontmost PIDs from CGWindowList for stable MRU hints.
        let frontApp = NSWorkspace.shared.frontmostApplication
        let frontPid = frontApp.map { pid_t($0.processIdentifier) }
        var seenPids = Set<pid_t>()
        var orderedApps: [NSRunningApplication] = []
        if let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] {
            for info in list {
                guard let layer = info[kCGWindowLayer as String] as? Int, layer == 0,
                      let pidNum = info[kCGWindowOwnerPID as String] as? NSNumber
                else { continue }
                let pid = pid_t(pidNum.int32Value)
                if pid == pid_t(selfPid) || !seenPids.insert(pid).inserted { continue }
                if let app = NSRunningApplication(processIdentifier: pid), app.activationPolicy == .regular {
                    orderedApps.append(app)
                }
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
            for (index, axWin) in axWins.enumerated() {
                let role = Self.copyString(axWin, attribute: kAXRoleAttribute as CFString) ?? ""
                let subrole = Self.copyString(axWin, attribute: kAXSubroleAttribute as CFString) ?? ""
                guard role == kAXWindowRole as String,
                      subrole.isEmpty || subrole == kAXStandardWindowSubrole as String
                else { continue }

                let title = Self.copyString(axWin, attribute: kAXTitleAttribute as CFString) ?? ""
                let frame = Self.copyFrame(axWin) ?? CoreRect(x: 0, y: 0, width: 0, height: 0)
                let minimized = Self.copyBool(axWin, attribute: kAXMinimizedAttribute as CFString) ?? false
                let isActive = focusedEl.map { CFEqual($0, axWin) } ?? false
                var id = "\(pid):\(index)"
                if let winNum = Self.cgWindowNumber(for: axWin) {
                    id = "cg:\(winNum)"
                }
                nextElements[id] = axWin
                if isActive { activeId = id }

                let monitorId = currentMonitors.first(where: { m in
                    let cx = frame.x + frame.width / 2
                    let cy = frame.y + frame.height / 2
                    return cx >= m.frame.x && cx < m.frame.x + m.frame.width
                        && cy >= m.frame.y && cy < m.frame.y + m.frame.height
                })?.id ?? currentMonitors.first?.id ?? ""

                var isSizeSettable: DarwinBoolean = false
                AXUIElementIsAttributeSettable(axWin, kAXSizeAttribute as CFString, &isSizeSettable)
                var closeButton: CFTypeRef?
                let hasClose = AXUIElementCopyAttributeValue(axWin, kAXCloseButtonAttribute as CFString, &closeButton) == .success
                var minButton: CFTypeRef?
                let hasMin = AXUIElementCopyAttributeValue(axWin, kAXMinimizeButtonAttribute as CFString, &minButton) == .success

                result.append(CoreWindowInfo(
                    id: id,
                    pid: UInt32(pid),
                    appName: appName,
                    title: title,
                    frame: frame,
                    monitorId: monitorId,
                    minimized: minimized,
                    maximized: false,
                    active: isActive,
                    normal: true,
                    resizable: isSizeSettable.boolValue,
                    closable: hasClose,
                    minimizable: hasMin,
                    isSelf: false
                ))
            }
        }

        axElements = nextElements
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
        guard let element = axElements[plan.windowId] else {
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

    private static func cgWindowNumber(for element: AXUIElement) -> CGWindowID? {
        // Public API does not expose AXUIElementGetWindow; match by pid+frame when possible.
        var pid: pid_t = 0
        AXUIElementGetPid(element, &pid)
        guard let frame = copyFrame(element),
              let list = CGWindowListCopyWindowInfo([.optionAll, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]]
        else { return nil }
        for info in list {
            guard let owner = info[kCGWindowOwnerPID as String] as? NSNumber,
                  owner.int32Value == pid,
                  let layer = info[kCGWindowLayer as String] as? Int, layer == 0,
                  let bounds = info[kCGWindowBounds as String] as? [String: Any],
                  let x = bounds["X"] as? NSNumber,
                  let y = bounds["Y"] as? NSNumber,
                  let w = bounds["Width"] as? NSNumber,
                  let h = bounds["Height"] as? NSNumber,
                  let num = info[kCGWindowNumber as String] as? NSNumber
            else { continue }
            if abs(Int32(x.doubleValue.rounded()) - frame.x) <= 2
                && abs(Int32(y.doubleValue.rounded()) - frame.y) <= 2
                && abs(Int32(w.doubleValue.rounded()) - frame.width) <= 2
                && abs(Int32(h.doubleValue.rounded()) - frame.height) <= 2
            {
                return num.uint32Value
            }
        }
        return nil
    }
}

// MARK: - Floating MRU window switcher HUD

private final class WindowSwitcherHUD {
    private let panel: NSPanel
    private let stack = NSStackView()
    private let hintLabel = NSTextField(labelWithString: "Release modifier to activate · Shift reverses · Esc cancels")

    init() {
        let panel = NSPanel(
            contentRect: NSRect(x: 0, y: 0, width: 520, height: 120),
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: false
        )
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = true
        panel.level = .floating
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .transient, .ignoresCycle]

        let bg = PaletteBackgroundView(frame: NSRect(x: 0, y: 0, width: 520, height: 120))
        panel.contentView = bg

        stack.translatesAutoresizingMaskIntoConstraints = false
        stack.orientation = .vertical
        stack.spacing = 4
        bg.addSubview(stack)

        hintLabel.translatesAutoresizingMaskIntoConstraints = false
        hintLabel.font = PaletteTheme.font(11, weight: .medium)
        hintLabel.textColor = PaletteTheme.secondaryText
        hintLabel.alignment = .center
        bg.addSubview(hintLabel)

        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: bg.topAnchor, constant: 14),
            stack.leadingAnchor.constraint(equalTo: bg.leadingAnchor, constant: 14),
            stack.trailingAnchor.constraint(equalTo: bg.trailingAnchor, constant: -14),

            hintLabel.topAnchor.constraint(equalTo: stack.bottomAnchor, constant: 10),
            hintLabel.leadingAnchor.constraint(equalTo: bg.leadingAnchor, constant: 14),
            hintLabel.trailingAnchor.constraint(equalTo: bg.trailingAnchor, constant: -14),
            hintLabel.bottomAnchor.constraint(equalTo: bg.bottomAnchor, constant: -12),
        ])
        self.panel = panel
    }

    func show(view: CoreSwitcherView) {
        for sub in stack.arrangedSubviews {
            stack.removeArrangedSubview(sub)
            sub.removeFromSuperview()
        }
        let maxVisible = min(view.items.count, 8)
        let start = max(0, min(view.selectedIndex - maxVisible / 2, max(0, view.items.count - maxVisible)))
        let end = min(view.items.count, start + maxVisible)
        for index in start..<end {
            let item = view.items[index]
            let selected = index == view.selectedIndex
            let row = NSView()
            row.translatesAutoresizingMaskIntoConstraints = false
            row.wantsLayer = true
            row.layer?.cornerRadius = 8
            if selected {
                row.layer?.backgroundColor = PaletteTheme.selectionBackground.cgColor
            }
            let titleText = item.title.isEmpty ? (item.appName.isEmpty ? "Untitled window" : item.appName) : item.title
            let title = NSTextField(labelWithString: titleText)
            title.translatesAutoresizingMaskIntoConstraints = false
            title.font = PaletteTheme.font(13.5, weight: selected ? .semibold : .medium)
            title.textColor = PaletteTheme.primaryText
            title.lineBreakMode = .byTruncatingTail
            row.addSubview(title)

            let subText = item.minimized ? "\(item.appName) · minimized" : item.appName
            let subtitle = NSTextField(labelWithString: subText)
            subtitle.translatesAutoresizingMaskIntoConstraints = false
            subtitle.font = PaletteTheme.font(11.5)
            subtitle.textColor = PaletteTheme.secondaryText
            subtitle.lineBreakMode = .byTruncatingTail
            row.addSubview(subtitle)

            NSLayoutConstraint.activate([
                row.heightAnchor.constraint(equalToConstant: 44),
                title.leadingAnchor.constraint(equalTo: row.leadingAnchor, constant: 12),
                title.trailingAnchor.constraint(equalTo: row.trailingAnchor, constant: -12),
                title.topAnchor.constraint(equalTo: row.topAnchor, constant: 6),
                subtitle.leadingAnchor.constraint(equalTo: title.leadingAnchor),
                subtitle.trailingAnchor.constraint(equalTo: title.trailingAnchor),
                subtitle.topAnchor.constraint(equalTo: title.bottomAnchor, constant: 1),
            ])
            stack.addArrangedSubview(row)
            row.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
        }
        let targetHeight = CGFloat(max(1, end - start) * 48 + 52)
        let mouse = NSEvent.mouseLocation
        let screen = NSScreen.screens.first { NSMouseInRect(mouse, $0.frame, false) } ?? NSScreen.main ?? NSScreen.screens.first
        if let screen = screen {
            let visible = screen.visibleFrame
            let frame = NSRect(
                x: visible.midX - 260,
                y: visible.midY - targetHeight / 2,
                width: 520,
                height: targetHeight
            )
            panel.setFrame(frame, display: true)
        }
        panel.orderFrontRegardless()
    }

    func hide() {
        panel.orderOut(nil)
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
    private let hud = WindowSwitcherHUD()
    private var handlerRef: EventHandlerRef?
    private var registeredRefs: [UInt32: EventHotKeyRef] = [:]
    private var idToAction: [UInt32: String] = [:]
    private var idToBinding: [UInt32: HotkeyBinding] = [:]
    private var escapeHotKeyRefs: [UInt32: EventHotKeyRef] = [:]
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
    }

    deinit {
        stop()
    }

    func handlesHotKey(signature: OSType, id: UInt32) -> Bool {
        let ids = Set(idToAction.keys).union(escapeHotKeyRefs.keys)
        return CarbonHotKeyRouter.shouldHandle(
            expectedSignature: Self.hotkeySignature,
            registeredIDs: ids,
            receivedSignature: signature,
            receivedID: id
        )
    }

    func start(launcherHotkey: HotkeyBinding?) {
        launcherHotkeyToken = launcherHotkey?.token
        refreshCapabilities()
        applyRegistrations()
    }

    func updateLauncherHotkey(_ binding: HotkeyBinding?) {
        launcherHotkeyToken = binding?.token
        applyRegistrations()
    }

    @discardableResult
    func refreshCapabilities() -> CoreCapabilityReport? {
        let report = try? core.wmSetCapabilities(
            platform: "macos",
            accessibilityGranted: adapter.isAccessibilityGranted
        )
        lastCapabilities = report
        return report
    }

    @discardableResult
    func refreshSnapshot() -> CoreWindowSnapshot {
        _ = refreshCapabilities()
        let snap = adapter.snapshot()
        _ = try? core.wmSetSnapshot(snap)
        return snap
    }

    func settingsAndDefaults() -> (settings: CoreWindowSettings, defaults: CoreWindowSettings)? {
        guard let result = try? core.wmSettingsGet(platform: "macos") else { return nil }
        return (result.settings, result.defaults)
    }

    func saveSettings(_ settings: CoreWindowSettings) -> Result<[CorePlannedShortcut], Error> {
        do {
            _ = try core.wmSettingsSet(settings)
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
            lastPlan = mutablePlan
            return
        }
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

    private func registerEscapeHotKeys(forCarbonModifiers raw: UInt32) {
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
                escapeHotKeyRefs[id] = ref
            }
        }
    }

    private func unregisterEscapeHotKeys() {
        for ref in escapeHotKeyRefs.values {
            UnregisterEventHotKey(ref)
        }
        escapeHotKeyRefs.removeAll()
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
        if escapeHotKeyRefs[id] != nil {
            if Thread.isMainThread {
                cancelSwitcher()
            } else {
                DispatchQueue.main.async { [weak self] in
                    self?.cancelSwitcher()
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
        hud.show(view: view)
    }

    private func installSwitcherMonitors(generation: UInt64, carbonModifiers: UInt32) {
        removeSwitcherMonitors()
        // Register chorded Escape (e.g. Option+Esc / Option+Shift+Esc) plus bare
        // Escape only while the HUD is open so Esc cancels even when another app
        // owns focus. Always keep the passive global keyDown monitor as fallback
        // for conflicting Escape chords or unexpected modifiers (zero event taps).
        registerEscapeHotKeys(forCarbonModifiers: carbonModifiers)
        switcherLocalFlagsMonitor = NSEvent.addLocalMonitorForEvents(matching: .flagsChanged) { [weak self] event in
            self?.handleSwitcherFlagsChanged(generation: generation, flags: event.modifierFlags)
            return event
        }
        switcherGlobalFlagsMonitor = NSEvent.addGlobalMonitorForEvents(matching: .flagsChanged) { [weak self] event in
            self?.handleSwitcherFlagsChanged(generation: generation, flags: event.modifierFlags)
        }
        switcherLocalKeyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            if event.keyCode == 53 {
                self?.cancelSwitcher(expectedGeneration: generation)
                return nil
            }
            return event
        }
        switcherGlobalKeyMonitor = NSEvent.addGlobalMonitorForEvents(matching: .keyDown) { [weak self] event in
            if event.keyCode == 53 {
                self?.cancelSwitcher(expectedGeneration: generation)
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

    private func removeSwitcherMonitors() {
        unregisterEscapeHotKeys()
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
        hud.hide()
        _ = try? core.wmSwitcher(op: "cancel")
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
    private let permissionLabel = NSTextField(wrappingLabelWithString: "")
    private let statusLabel = NSTextField(wrappingLabelWithString: "")
    private let shortcutsStack = NSStackView()
    private var shortcutFields: [String: NSTextField] = [:]
    private var conflictLabels: [String: NSTextField] = [:]
    private var currentDefaults: [String: String] = [:]

    init(coordinator: WindowManagementCoordinator) {
        self.coordinator = coordinator
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 620, height: 640),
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

        permissionLabel.translatesAutoresizingMaskIntoConstraints = false
        permissionLabel.font = NSFont.systemFont(ofSize: 12)
        permissionLabel.textColor = .secondaryLabelColor
        content.addSubview(permissionLabel)

        let requestBtn = NSButton(title: "Request Accessibility…", target: self, action: #selector(requestPermission(_:)))
        requestBtn.translatesAutoresizingMaskIntoConstraints = false
        let openSettingsBtn = NSButton(title: "Open System Settings…", target: self, action: #selector(openSystemSettings(_:)))
        openSettingsBtn.translatesAutoresizingMaskIntoConstraints = false
        content.addSubview(requestBtn)
        content.addSubview(openSettingsBtn)

        let hint = NSTextField(wrappingLabelWithString: "Per-action shortcuts (e.g. option+tab, ctrl+alt+left; leave blank to unbind). Cmd+Tab, Cmd+Space and occupied shortcuts are never stolen.")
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
            heading.topAnchor.constraint(equalTo: content.topAnchor, constant: 20),
            heading.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 20),
            enabledCheckbox.topAnchor.constraint(equalTo: heading.bottomAnchor, constant: 12),
            enabledCheckbox.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            minimizedCheckbox.topAnchor.constraint(equalTo: enabledCheckbox.bottomAnchor, constant: 6),
            minimizedCheckbox.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            permissionLabel.topAnchor.constraint(equalTo: minimizedCheckbox.bottomAnchor, constant: 10),
            permissionLabel.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            permissionLabel.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -20),
            requestBtn.topAnchor.constraint(equalTo: permissionLabel.bottomAnchor, constant: 8),
            requestBtn.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            openSettingsBtn.centerYAnchor.constraint(equalTo: requestBtn.centerYAnchor),
            openSettingsBtn.leadingAnchor.constraint(equalTo: requestBtn.trailingAnchor, constant: 8),
            hint.topAnchor.constraint(equalTo: requestBtn.bottomAnchor, constant: 12),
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
        permissionLabel.stringValue = caps.map { "\($0.summary) \($0.setupGuidance)" } ?? "Accessibility status unavailable."
        guard let loaded = coordinator.settingsAndDefaults() else { return }
        currentDefaults = loaded.defaults.shortcuts
        enabledCheckbox.state = loaded.settings.enabled ? .on : .off
        minimizedCheckbox.state = loaded.settings.includeMinimizedInSwitcher ? .on : .off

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
        let settings = CoreWindowSettings(
            enabled: enabledCheckbox.state == .on,
            shortcuts: map,
            includeMinimizedInSwitcher: minimizedCheckbox.state == .on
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
