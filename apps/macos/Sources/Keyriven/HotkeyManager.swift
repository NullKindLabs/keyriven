import AppKit
import Carbon.HIToolbox

/// A global chord expressed with Carbon virtual key codes and modifier masks.
struct HotkeyBinding: Equatable, Hashable {
    let keyCode: UInt32
    let modifiers: UInt32
    let displayName: String
    let token: String

    var chord: HotkeyChord {
        HotkeyChord(keyCode: keyCode, modifiers: modifiers)
    }
}

struct HotkeyChord: Hashable {
    let keyCode: UInt32
    let modifiers: UInt32
}

/// Chooses a non-occupied Space chord. Cmd+Space is never stolen from
/// Spotlight: it is not in the automatic candidate list at all, enabled macOS
/// symbolic hotkeys are consulted before registering, and
/// `RegisterEventHotKey` failure (occupied by another app) falls through to
/// the next candidate. The only way to request Cmd+Space is the explicit
/// `KEYRIVEN_HOTKEY=cmd+space` override, and even that still respects
/// occupancy. No event taps or low-level hooks are used.
enum HotkeyPlanner {
    static let spaceKeyCode: UInt32 = 49
    private static let relevantModifiers = UInt32(cmdKey | shiftKey | optionKey | controlKey)

    /// `com.apple.symbolichotkeys` stores NSEvent modifier flags (for example
    /// 1048576 for Command), while RegisterEventHotKey uses Carbon masks.
    /// Normalize either representation to a Carbon mask.
    static func normalizedModifiers(_ raw: UInt32) -> UInt32 {
        var modifiers: UInt32 = 0
        if raw & UInt32(NSEvent.ModifierFlags.command.rawValue) != 0 {
            modifiers |= UInt32(cmdKey)
        }
        if raw & UInt32(NSEvent.ModifierFlags.shift.rawValue) != 0 {
            modifiers |= UInt32(shiftKey)
        }
        if raw & UInt32(NSEvent.ModifierFlags.option.rawValue) != 0 {
            modifiers |= UInt32(optionKey)
        }
        if raw & UInt32(NSEvent.ModifierFlags.control.rawValue) != 0 {
            modifiers |= UInt32(controlKey)
        }
        if modifiers != 0 {
            return modifiers
        }
        return raw & relevantModifiers
    }

    /// Automatic candidates. Option+Space is the default; Cmd+Space is
    /// deliberately absent so it can never be registered as an automatic
    /// fallback. Explicit `KEYRIVEN_HOTKEY` overrides are inserted separately.
    static let defaults: [HotkeyBinding] = [
        HotkeyBinding(
            keyCode: spaceKeyCode,
            modifiers: UInt32(optionKey),
            displayName: "⌥Space",
            token: "option+space"
        ),
        HotkeyBinding(
            keyCode: spaceKeyCode,
            modifiers: UInt32(controlKey),
            displayName: "⌃Space",
            token: "control+space"
        ),
        HotkeyBinding(
            keyCode: spaceKeyCode,
            modifiers: UInt32(cmdKey | shiftKey),
            displayName: "⇧⌘Space",
            token: "cmd+shift+space"
        ),
        HotkeyBinding(
            keyCode: spaceKeyCode,
            modifiers: UInt32(optionKey | shiftKey),
            displayName: "⌥⇧Space",
            token: "option+shift+space"
        ),
        HotkeyBinding(
            keyCode: spaceKeyCode,
            modifiers: UInt32(controlKey | optionKey),
            displayName: "⌃⌥Space",
            token: "control+option+space"
        ),
    ]

    /// Parse the optional `KEYRIVEN_HOTKEY` override. Supported form:
    /// modifiers joined with `+` followed by `space`, e.g. `option+space`.
    static func parse(_ spec: String) -> HotkeyBinding? {
        let parts = spec.lowercased()
            .split(separator: "+")
            .map { String($0).trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }
        guard !parts.isEmpty else { return nil }
        var modifiers: UInt32 = 0
        var sawSpace = false
        for part in parts {
            switch part {
            case "cmd", "command":
                modifiers |= UInt32(cmdKey)
            case "opt", "option", "alt":
                modifiers |= UInt32(optionKey)
            case "ctrl", "control":
                modifiers |= UInt32(controlKey)
            case "shift":
                modifiers |= UInt32(shiftKey)
            case "space":
                sawSpace = true
            default:
                return nil
            }
        }
        guard sawSpace, modifiers != 0 else { return nil }
        return HotkeyBinding(
            keyCode: spaceKeyCode,
            modifiers: modifiers,
            displayName: displayName(for: modifiers),
            token: spec.lowercased().replacingOccurrences(of: " ", with: "")
        )
    }

    static func displayName(for modifiers: UInt32) -> String {
        var prefix = ""
        if modifiers & UInt32(controlKey) != 0 { prefix += "⌃" }
        if modifiers & UInt32(optionKey) != 0 { prefix += "⌥" }
        if modifiers & UInt32(shiftKey) != 0 { prefix += "⇧" }
        if modifiers & UInt32(cmdKey) != 0 { prefix += "⌘" }
        return prefix + "Space"
    }

    static func candidates(override: String?) -> [HotkeyBinding] {
        var list = defaults
        if let override = override, let parsed = parse(override) {
            list.removeAll { $0.chord == parsed.chord }
            list.insert(parsed, at: 0)
        }
        return list
    }

    /// Pick the first candidate that is neither reserved by a system symbolic
    /// hotkey nor rejected by `isAvailable` (normally `RegisterEventHotKey`).
    static func select(
        override: String?,
        occupied: Set<HotkeyChord>,
        isAvailable: (HotkeyBinding) -> Bool
    ) -> HotkeyBinding? {
        for binding in candidates(override: override) {
            if occupied.contains(binding.chord) {
                continue
            }
            if isAvailable(binding) {
                return binding
            }
        }
        return nil
    }

    private static func uint32Value(_ raw: Any?) -> UInt32? {
        if let number = raw as? NSNumber {
            return number.uint32Value
        }
        if let value = raw as? Int, value >= 0, value <= Int(UInt32.max) {
            return UInt32(value)
        }
        return nil
    }

    private static func boolValue(_ raw: Any?) -> Bool {
        if let number = raw as? NSNumber {
            return number.boolValue
        }
        if let value = raw as? Bool {
            return value
        }
        return false
    }

    /// Parse `AppleSymbolicHotKeys` entries from the preferences domain. Each
    /// entry's `value.parameters` array is `[characterCode, virtualKeyCode,
    /// modifierFlags]` (for example `[32, 49, 1048576]` for Command+Space).
    static func symbolicHotkeys(fromEntries entries: [String: Any]) -> Set<HotkeyChord> {
        var occupied = Set<HotkeyChord>()
        for rawEntry in entries.values {
            guard let entry = rawEntry as? [String: Any],
                  boolValue(entry["enabled"]),
                  let value = entry["value"] as? [String: Any],
                  let parameters = value["parameters"] as? [Any],
                  parameters.count >= 3,
                  let keyCode = uint32Value(parameters[1]),
                  let modifiers = uint32Value(parameters[2])
            else {
                continue
            }
            let masked = normalizedModifiers(modifiers)
            if masked != 0 {
                occupied.insert(HotkeyChord(keyCode: keyCode, modifiers: masked))
            }
        }
        return occupied
    }

    /// Enabled symbolic hotkeys reported by HIToolbox itself, which already
    /// carries Carbon key codes and modifier masks.
    private static func enabledCarbonSymbolicHotkeys() -> Set<HotkeyChord>? {
        var shortcutsUnmanaged: Unmanaged<CFArray>?
        guard CopySymbolicHotKeys(&shortcutsUnmanaged) == noErr,
              let shortcuts = shortcutsUnmanaged?.takeRetainedValue() as? [[String: Any]]
        else {
            return nil
        }
        var occupied = Set<HotkeyChord>()
        for entry in shortcuts {
            guard boolValue(entry[kHISymbolicHotKeyEnabled]),
                  let keyCode = uint32Value(entry[kHISymbolicHotKeyCode]),
                  let modifiers = uint32Value(entry[kHISymbolicHotKeyModifiers])
            else {
                continue
            }
            let masked = normalizedModifiers(modifiers)
            if masked != 0 {
                occupied.insert(HotkeyChord(keyCode: keyCode, modifiers: masked))
            }
        }
        return occupied
    }

    private static func symbolicHotkeysDictionary() -> [String: Any]? {
        if let defaults = UserDefaults(suiteName: "com.apple.symbolichotkeys"),
           let dictionary = defaults.dictionary(forKey: "AppleSymbolicHotKeys"),
           !dictionary.isEmpty
        {
            return dictionary
        }
        let plistURL = FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Preferences/com.apple.symbolichotkeys.plist")
        if let data = try? Data(contentsOf: plistURL),
           let plist = try? PropertyListSerialization.propertyList(from: data, options: [], format: nil),
           let root = plist as? [String: Any],
           let entries = root["AppleSymbolicHotKeys"] as? [String: Any]
        {
            return entries
        }
        return nil
    }

    /// Enabled symbolic hotkeys from `com.apple.symbolichotkeys` (Spotlight,
    /// Finder search, input sources, Mission Control, and so on). If neither
    /// source can be read, conservatively reserve Cmd+Space.
    static func enabledSystemHotkeys() -> Set<HotkeyChord> {
        if let live = enabledCarbonSymbolicHotkeys() {
            return live
        }
        if let entries = symbolicHotkeysDictionary() {
            return symbolicHotkeys(fromEntries: entries)
        }
        return [HotkeyChord(keyCode: spaceKeyCode, modifiers: UInt32(cmdKey))]
    }
}

/// One toggle per physical hotkey press: ignore Carbon auto-repeat until the
/// matching release arrives. Resetting on stop prevents a stuck key state.
struct HotkeyPressGate: Equatable {
    private(set) var isDown = false

    mutating func press() -> Bool {
        guard !isDown else { return false }
        isDown = true
        return true
    }

    mutating func release() {
        isDown = false
    }

    mutating func reset() {
        isDown = false
    }
}

/// Registers exactly one global hotkey through Carbon's RegisterEventHotKey.
/// Carbon reports collisions with other hotkeys instead of overriding them.
final class HotkeyManager {
    fileprivate static let signature: OSType = 0x4B56_5256 // 'KVRV'

    private var hotKeyRef: EventHotKeyRef?
    private var handlerRef: EventHandlerRef?
    private var onToggle: (() -> Void)?
    private(set) var activeBinding: HotkeyBinding?
    private var hotKeyID = EventHotKeyID(signature: HotkeyManager.signature, id: 1)
    private var pressGate = HotkeyPressGate()

    func start(onToggle: @escaping () -> Void) -> HotkeyBinding? {
        stop()
        self.onToggle = onToggle
        guard installHandlerIfNeeded() else {
            self.onToggle = nil
            return nil
        }

        let occupied = HotkeyPlanner.enabledSystemHotkeys()
        let override = ProcessInfo.processInfo.environment["KEYRIVEN_HOTKEY"]
        if let binding = HotkeyPlanner.select(
            override: override,
            occupied: occupied,
            isAvailable: { [self] binding in
                var reference: EventHotKeyRef?
                let status = RegisterEventHotKey(
                    binding.keyCode,
                    binding.modifiers,
                    hotKeyID,
                    GetApplicationEventTarget(),
                    0,
                    &reference
                )
                if status == noErr, let reference = reference {
                    hotKeyRef = reference
                    return true
                }
                return false
            }
        ) {
            activeBinding = binding
            return binding
        }
        stop()
        return nil
    }

    func stop() {
        if let reference = hotKeyRef {
            UnregisterEventHotKey(reference)
            hotKeyRef = nil
        }
        if let handler = handlerRef {
            RemoveEventHandler(handler)
            handlerRef = nil
        }
        activeBinding = nil
        onToggle = nil
        pressGate.reset()
    }

    deinit {
        stop()
    }

    private func installHandlerIfNeeded() -> Bool {
        guard handlerRef == nil else { return true }
        let eventTypes = [
            EventTypeSpec(
                eventClass: OSType(kEventClassKeyboard),
                eventKind: UInt32(kEventHotKeyPressed)
            ),
            EventTypeSpec(
                eventClass: OSType(kEventClassKeyboard),
                eventKind: UInt32(kEventHotKeyReleased)
            ),
        ]
        let userData = Unmanaged.passUnretained(self).toOpaque()
        let status = eventTypes.withUnsafeBufferPointer { buffer in
            InstallEventHandler(
                GetApplicationEventTarget(),
                hotKeyCallback,
                buffer.count,
                buffer.baseAddress,
                userData,
                &handlerRef
            )
        }
        guard status == noErr, handlerRef != nil else {
            handlerRef = nil
            return false
        }
        return true
    }

    fileprivate func handleHotKeyPressed() {
        guard pressGate.press() else { return }
        if Thread.isMainThread {
            onToggle?()
        } else {
            DispatchQueue.main.async { [weak self] in
                self?.onToggle?()
            }
        }
    }

    fileprivate func handleHotKeyReleased() {
        pressGate.release()
    }
}

private let hotKeyCallback: EventHandlerUPP = { _, event, userData in
    guard let event = event, let userData = userData else {
        return OSStatus(eventNotHandledErr)
    }
    var identifier = EventHotKeyID()
    let status = GetEventParameter(
        event,
        EventParamName(kEventParamDirectObject),
        EventParamType(typeEventHotKeyID),
        nil,
        MemoryLayout<EventHotKeyID>.size,
        nil,
        &identifier
    )
    guard status == noErr, identifier.signature == HotkeyManager.signature else {
        return OSStatus(eventNotHandledErr)
    }
    let manager = Unmanaged<HotkeyManager>.fromOpaque(userData).takeUnretainedValue()
    switch Int(GetEventKind(event)) {
    case kEventHotKeyPressed:
        manager.handleHotKeyPressed()
        return noErr
    case kEventHotKeyReleased:
        manager.handleHotKeyReleased()
        return noErr
    default:
        return OSStatus(eventNotHandledErr)
    }
}
