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

enum HotkeyUpdateResult: Equatable {
    case applied(HotkeyBinding)
    case conflict(HotkeyBinding)
    case unavailable
}

/// Chooses a non-occupied Space chord. Control+Space is the default. Cmd+Space
/// is never stolen from Spotlight: it is not in the automatic candidate list
/// at all, enabled macOS symbolic hotkeys (including input sources) are
/// consulted before registering, and `RegisterEventHotKey` failure (occupied
/// by another app) falls through to the next candidate. The only automatic
/// ways to request Cmd+Space are the explicit `KEYRIVEN_HOTKEY=cmd+space`
/// override or a user-recorded shortcut in Settings; both still respect
/// occupancy. No event taps or low-level hooks are used.
enum HotkeyPlanner {
    static let spaceKeyCode: UInt32 = 49
    private static let relevantModifiers = UInt32(cmdKey | shiftKey | optionKey | controlKey)

    struct KeyDefinition: Equatable {
        let keyCode: UInt32
        let token: String
        let display: String
    }

    /// Common macOS virtual key codes used by the native shortcut recorder.
    private static let keyDefinitions: [KeyDefinition] = [
        KeyDefinition(keyCode: 0, token: "a", display: "A"),
        KeyDefinition(keyCode: 1, token: "s", display: "S"),
        KeyDefinition(keyCode: 2, token: "d", display: "D"),
        KeyDefinition(keyCode: 3, token: "f", display: "F"),
        KeyDefinition(keyCode: 4, token: "h", display: "H"),
        KeyDefinition(keyCode: 5, token: "g", display: "G"),
        KeyDefinition(keyCode: 6, token: "z", display: "Z"),
        KeyDefinition(keyCode: 7, token: "x", display: "X"),
        KeyDefinition(keyCode: 8, token: "c", display: "C"),
        KeyDefinition(keyCode: 9, token: "v", display: "V"),
        KeyDefinition(keyCode: 11, token: "b", display: "B"),
        KeyDefinition(keyCode: 12, token: "q", display: "Q"),
        KeyDefinition(keyCode: 13, token: "w", display: "W"),
        KeyDefinition(keyCode: 14, token: "e", display: "E"),
        KeyDefinition(keyCode: 15, token: "r", display: "R"),
        KeyDefinition(keyCode: 16, token: "y", display: "Y"),
        KeyDefinition(keyCode: 17, token: "t", display: "T"),
        KeyDefinition(keyCode: 18, token: "1", display: "1"),
        KeyDefinition(keyCode: 19, token: "2", display: "2"),
        KeyDefinition(keyCode: 20, token: "3", display: "3"),
        KeyDefinition(keyCode: 21, token: "4", display: "4"),
        KeyDefinition(keyCode: 22, token: "6", display: "6"),
        KeyDefinition(keyCode: 23, token: "5", display: "5"),
        KeyDefinition(keyCode: 24, token: "equal", display: "="),
        KeyDefinition(keyCode: 25, token: "9", display: "9"),
        KeyDefinition(keyCode: 26, token: "7", display: "7"),
        KeyDefinition(keyCode: 27, token: "minus", display: "-"),
        KeyDefinition(keyCode: 28, token: "8", display: "8"),
        KeyDefinition(keyCode: 29, token: "0", display: "0"),
        KeyDefinition(keyCode: 30, token: "rightbracket", display: "]"),
        KeyDefinition(keyCode: 31, token: "o", display: "O"),
        KeyDefinition(keyCode: 32, token: "u", display: "U"),
        KeyDefinition(keyCode: 33, token: "leftbracket", display: "["),
        KeyDefinition(keyCode: 34, token: "i", display: "I"),
        KeyDefinition(keyCode: 35, token: "p", display: "P"),
        KeyDefinition(keyCode: 36, token: "return", display: "↩"),
        KeyDefinition(keyCode: 37, token: "l", display: "L"),
        KeyDefinition(keyCode: 38, token: "j", display: "J"),
        KeyDefinition(keyCode: 39, token: "quote", display: "'"),
        KeyDefinition(keyCode: 40, token: "k", display: "K"),
        KeyDefinition(keyCode: 41, token: "semicolon", display: ";"),
        KeyDefinition(keyCode: 42, token: "backslash", display: "\\"),
        KeyDefinition(keyCode: 43, token: "comma", display: ","),
        KeyDefinition(keyCode: 44, token: "slash", display: "/"),
        KeyDefinition(keyCode: 45, token: "n", display: "N"),
        KeyDefinition(keyCode: 46, token: "m", display: "M"),
        KeyDefinition(keyCode: 47, token: "period", display: "."),
        KeyDefinition(keyCode: 48, token: "tab", display: "⇥"),
        KeyDefinition(keyCode: 49, token: "space", display: "Space"),
        KeyDefinition(keyCode: 50, token: "grave", display: "`"),
        KeyDefinition(keyCode: 51, token: "delete", display: "⌫"),
        KeyDefinition(keyCode: 53, token: "escape", display: "⎋"),
        KeyDefinition(keyCode: 96, token: "f5", display: "F5"),
        KeyDefinition(keyCode: 97, token: "f6", display: "F6"),
        KeyDefinition(keyCode: 98, token: "f7", display: "F7"),
        KeyDefinition(keyCode: 99, token: "f3", display: "F3"),
        KeyDefinition(keyCode: 100, token: "f8", display: "F8"),
        KeyDefinition(keyCode: 101, token: "f9", display: "F9"),
        KeyDefinition(keyCode: 103, token: "f11", display: "F11"),
        KeyDefinition(keyCode: 109, token: "f10", display: "F10"),
        KeyDefinition(keyCode: 111, token: "f12", display: "F12"),
        KeyDefinition(keyCode: 115, token: "home", display: "↖"),
        KeyDefinition(keyCode: 116, token: "pageup", display: "⇞"),
        KeyDefinition(keyCode: 117, token: "forwarddelete", display: "⌦"),
        KeyDefinition(keyCode: 118, token: "f4", display: "F4"),
        KeyDefinition(keyCode: 119, token: "end", display: "↘"),
        KeyDefinition(keyCode: 120, token: "f2", display: "F2"),
        KeyDefinition(keyCode: 121, token: "pagedown", display: "⇟"),
        KeyDefinition(keyCode: 122, token: "f1", display: "F1"),
        KeyDefinition(keyCode: 123, token: "left", display: "←"),
        KeyDefinition(keyCode: 124, token: "right", display: "→"),
        KeyDefinition(keyCode: 125, token: "down", display: "↓"),
        KeyDefinition(keyCode: 126, token: "up", display: "↑"),
    ]

    static func keyDefinition(forKeyCode keyCode: UInt32) -> KeyDefinition {
        keyDefinitions.first { $0.keyCode == keyCode }
            ?? KeyDefinition(keyCode: keyCode, token: "key\(keyCode)", display: "Key \(keyCode)")
    }

    static func keyDefinition(forToken token: String) -> KeyDefinition? {
        if let exact = keyDefinitions.first(where: { $0.token == token }) {
            return exact
        }
        if token.hasPrefix("key"), let keyCode = UInt32(token.dropFirst(3)) {
            return KeyDefinition(keyCode: keyCode, token: token, display: "Key \(keyCode)")
        }
        return nil
    }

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

    /// Automatic candidates. Control+Space is the default, then Option+Space;
    /// Cmd+Space is deliberately absent so it can never be registered as an
    /// automatic fallback. Explicit `KEYRIVEN_HOTKEY` overrides and persisted
    /// Settings choices are inserted separately and still respect occupancy.
    static let defaults: [HotkeyBinding] = [
        HotkeyBinding(
            keyCode: spaceKeyCode,
            modifiers: UInt32(controlKey),
            displayName: "⌃Space",
            token: "control+space"
        ),
        HotkeyBinding(
            keyCode: spaceKeyCode,
            modifiers: UInt32(optionKey),
            displayName: "⌥Space",
            token: "option+space"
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

    static func tokenString(modifiers: UInt32, keyToken: String) -> String {
        var parts: [String] = []
        if modifiers & UInt32(cmdKey) != 0 { parts.append("cmd") }
        if modifiers & UInt32(controlKey) != 0 { parts.append("control") }
        if modifiers & UInt32(optionKey) != 0 { parts.append("option") }
        if modifiers & UInt32(shiftKey) != 0 { parts.append("shift") }
        parts.append(keyToken)
        return parts.joined(separator: "+")
    }

    /// Build a binding from a recorded key event. At least one modifier is
    /// required; unknown key codes still persist via the `key<code>` token.
    static func recorded(keyCode: UInt32, modifiers rawModifiers: UInt32) -> HotkeyBinding? {
        let modifiers = normalizedModifiers(rawModifiers)
        guard modifiers != 0 else { return nil }
        let key = keyDefinition(forKeyCode: keyCode)
        return HotkeyBinding(
            keyCode: keyCode,
            modifiers: modifiers,
            displayName: displayName(for: modifiers, key: key.display),
            token: tokenString(modifiers: modifiers, keyToken: key.token)
        )
    }

    /// Parse an optional `KEYRIVEN_HOTKEY` override or a persisted Settings
    /// token. Supported form: modifiers joined with `+` followed by a key token,
    /// e.g. `control+space` or `control+shift+k`.
    static func parse(_ spec: String) -> HotkeyBinding? {
        let parts = spec.lowercased()
            .split(separator: "+")
            .map { String($0).trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }
        guard !parts.isEmpty else { return nil }
        var modifiers: UInt32 = 0
        var key: KeyDefinition?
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
            default:
                guard key == nil, let parsedKey = keyDefinition(forToken: part) else {
                    return nil
                }
                key = parsedKey
            }
        }
        guard let key = key, modifiers != 0 else { return nil }
        return HotkeyBinding(
            keyCode: key.keyCode,
            modifiers: modifiers,
            displayName: displayName(for: modifiers, key: key.display),
            token: tokenString(modifiers: modifiers, keyToken: key.token)
        )
    }

    static func displayName(for modifiers: UInt32, key: String = "Space") -> String {
        var prefix = ""
        if modifiers & UInt32(controlKey) != 0 { prefix += "⌃" }
        if modifiers & UInt32(optionKey) != 0 { prefix += "⌥" }
        if modifiers & UInt32(shiftKey) != 0 { prefix += "⇧" }
        if modifiers & UInt32(cmdKey) != 0 { prefix += "⌘" }
        return prefix + key
    }

    static func candidates(override: String?, preferred: HotkeyBinding? = nil) -> [HotkeyBinding] {
        var list = defaults
        func insertFront(_ binding: HotkeyBinding) {
            list.removeAll { $0.chord == binding.chord }
            list.insert(binding, at: 0)
        }
        if let preferred = preferred {
            insertFront(preferred)
        }
        if let override = override, let parsed = parse(override) {
            insertFront(parsed)
        }
        return list
    }

    /// Pick the first candidate that is neither reserved by a system symbolic
    /// hotkey nor rejected by `isAvailable` (normally `RegisterEventHotKey`).
    static func select(
        override: String?,
        occupied: Set<HotkeyChord>,
        preferred: HotkeyBinding? = nil,
        isAvailable: (HotkeyBinding) -> Bool
    ) -> HotkeyBinding? {
        for binding in candidates(override: override, preferred: preferred) {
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

    /// Merge both system occupancy sources so input-source and other symbolic
    /// shortcuts stored only in `com.apple.symbolichotkeys` are still honored
    /// even when `CopySymbolicHotKeys` returns a partial live list. If neither
    /// source can be read, conservatively reserve Cmd+Space.
    static func mergeSystemHotkeys(
        live: Set<HotkeyChord>?,
        plistEntries: [String: Any]?
    ) -> Set<HotkeyChord> {
        var occupied = Set<HotkeyChord>()
        var readAnySource = false
        if let live = live {
            occupied.formUnion(live)
            readAnySource = true
        }
        if let plistEntries = plistEntries {
            occupied.formUnion(symbolicHotkeys(fromEntries: plistEntries))
            readAnySource = true
        }
        if !readAnySource {
            occupied.insert(HotkeyChord(keyCode: spaceKeyCode, modifiers: UInt32(cmdKey)))
        }
        return occupied
    }

    /// Enabled symbolic hotkeys from `com.apple.symbolichotkeys` (Spotlight,
    /// Finder search, input sources, Mission Control, and so on).
    static func enabledSystemHotkeys() -> Set<HotkeyChord> {
        mergeSystemHotkeys(
            live: enabledCarbonSymbolicHotkeys(),
            plistEntries: symbolicHotkeysDictionary()
        )
    }
}

/// Transactional registration state. A new chord is registered before the old
/// registration is released; conflicts keep the previous handle and binding.
final class HotkeyRegistrationModel<Handle> {
    private let occupied: () -> Set<HotkeyChord>
    private let register: (HotkeyBinding) -> Handle?
    private let unregister: (Handle) -> Void
    private(set) var activeBinding: HotkeyBinding?
    private var activeHandle: Handle?

    init(
        occupied: @escaping () -> Set<HotkeyChord>,
        register: @escaping (HotkeyBinding) -> Handle?,
        unregister: @escaping (Handle) -> Void
    ) {
        self.occupied = occupied
        self.register = register
        self.unregister = unregister
    }

    func apply(_ binding: HotkeyBinding) -> HotkeyUpdateResult {
        if occupied().contains(binding.chord) {
            return .conflict(binding)
        }
        if activeBinding?.chord == binding.chord {
            activeBinding = binding
            return .applied(binding)
        }
        guard let newHandle = register(binding) else {
            return .conflict(binding)
        }
        let oldHandle = activeHandle
        activeHandle = newHandle
        activeBinding = binding
        if let oldHandle = oldHandle {
            unregister(oldHandle)
        }
        return .applied(binding)
    }

    func start(preferred: HotkeyBinding?, override: String?) -> HotkeyBinding? {
        for binding in HotkeyPlanner.candidates(override: override, preferred: preferred) {
            if occupied().contains(binding.chord) {
                continue
            }
            let result = apply(binding)
            if case .applied(let applied) = result {
                return applied
            }
        }
        return nil
    }

    func resetToDefault() -> HotkeyUpdateResult {
        let defaults = HotkeyPlanner.candidates(override: nil, preferred: nil)
        for binding in defaults {
            let result = apply(binding)
            if case .applied = result {
                return result
            }
        }
        return .conflict(defaults.first ?? HotkeyBinding(
            keyCode: HotkeyPlanner.spaceKeyCode,
            modifiers: UInt32(controlKey),
            displayName: "⌃Space",
            token: "control+space"
        ))
    }

    func stop() {
        if let handle = activeHandle {
            unregister(handle)
        }
        activeHandle = nil
        activeBinding = nil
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

/// Pure Carbon hotkey event routing predicate so each handler declines
/// unrelated signatures and unregistered IDs with `eventNotHandledErr`.
enum CarbonHotKeyRouter {
    static func shouldHandle(
        expectedSignature: OSType,
        registeredIDs: Set<UInt32>,
        receivedSignature: OSType,
        receivedID: UInt32
    ) -> Bool {
        receivedSignature == expectedSignature && registeredIDs.contains(receivedID)
    }
}

/// Registers exactly one global hotkey through Carbon's RegisterEventHotKey.
/// Carbon reports collisions with other hotkeys instead of overriding them.
final class HotkeyManager {
    static let signature: OSType = 0x4B56_5256 // 'KVRV'

    private struct CarbonHotKeyHandle {
        let ref: EventHotKeyRef
        let id: UInt32
    }

    private var handlerRef: EventHandlerRef?
    private var registration: HotkeyRegistrationModel<CarbonHotKeyHandle>?
    private var registeredIDs: Set<UInt32> = []
    private var onToggle: (() -> Void)?
    private var hotKeySequence: UInt32 = 0
    private var pressGate = HotkeyPressGate()

    var activeBinding: HotkeyBinding? {
        registration?.activeBinding
    }

    func handlesHotKey(signature: OSType, id: UInt32) -> Bool {
        CarbonHotKeyRouter.shouldHandle(
            expectedSignature: Self.signature,
            registeredIDs: registeredIDs,
            receivedSignature: signature,
            receivedID: id
        )
    }

    func start(onToggle: @escaping () -> Void) -> HotkeyBinding? {
        start(onToggle: onToggle, preferred: nil)
    }

    func start(onToggle: @escaping () -> Void, preferred: HotkeyBinding?) -> HotkeyBinding? {
        stop()
        self.onToggle = onToggle
        guard installHandlerIfNeeded() else {
            self.onToggle = nil
            return nil
        }

        let model = HotkeyRegistrationModel<CarbonHotKeyHandle>(
            occupied: { HotkeyPlanner.enabledSystemHotkeys() },
            register: { [weak self] binding in
                self?.registerCarbon(binding)
            },
            unregister: { [weak self] handle in
                self?.registeredIDs.remove(handle.id)
                UnregisterEventHotKey(handle.ref)
            }
        )
        registration = model
        let override = ProcessInfo.processInfo.environment["KEYRIVEN_HOTKEY"]
        if let binding = model.start(preferred: preferred, override: override) {
            return binding
        }
        stop()
        return nil
    }

    private func registerCarbon(_ binding: HotkeyBinding) -> CarbonHotKeyHandle? {
        hotKeySequence &+= 1
        if hotKeySequence == 0 {
            hotKeySequence = 1
        }
        let id = hotKeySequence
        let identifier = EventHotKeyID(signature: HotkeyManager.signature, id: id)
        var reference: EventHotKeyRef?
        let status = RegisterEventHotKey(
            binding.keyCode,
            binding.modifiers,
            identifier,
            GetApplicationEventTarget(),
            0,
            &reference
        )
        guard status == noErr, let reference = reference else { return nil }
        registeredIDs.insert(id)
        return CarbonHotKeyHandle(ref: reference, id: id)
    }

    /// Try a user-chosen chord transactionally. On conflict the previous
    /// registration and binding remain active.
    func update(binding: HotkeyBinding) -> HotkeyUpdateResult {
        guard let registration = registration else { return .unavailable }
        return registration.apply(binding)
    }

    /// Restore the automatic default/fallback candidate list without losing a
    /// working prior registration if no safe candidate can be registered.
    func resetToDefault() -> HotkeyUpdateResult {
        guard let registration = registration else { return .unavailable }
        return registration.resetToDefault()
    }

    func stop() {
        registration?.stop()
        registration = nil
        registeredIDs.removeAll()
        if let handler = handlerRef {
            RemoveEventHandler(handler)
            handlerRef = nil
        }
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
    guard status == noErr, managerHandlesEvent(userData: userData, identifier: identifier) else {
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

private func managerHandlesEvent(userData: UnsafeMutableRawPointer, identifier: EventHotKeyID) -> Bool {
    let manager = Unmanaged<HotkeyManager>.fromOpaque(userData).takeUnretainedValue()
    return manager.handlesHotKey(signature: identifier.signature, id: identifier.id)
}
