import AppKit
import KeyrivenBridge

/// Persists the user's chosen global shortcut as a canonical token.
final class HotkeyPreferenceStore {
    static let storageKey = "KeyrivenHotkey"

    private let defaults: UserDefaults

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
    }

    var storedToken: String? {
        defaults.string(forKey: Self.storageKey)
    }

    func load() -> HotkeyBinding? {
        guard let token = storedToken else { return nil }
        return HotkeyPlanner.parse(token)
    }

    func save(_ binding: HotkeyBinding) {
        defaults.set(binding.token, forKey: Self.storageKey)
    }

    func reset() {
        defaults.removeObject(forKey: Self.storageKey)
    }
}

/// Native shortcut recorder: focus or click the control, then press a chord.
/// Escape cancels recording; at least one modifier is required.
final class ShortcutRecorderView: NSView {
    var onRecord: ((HotkeyBinding) -> Void)?
    var onCancel: (() -> Void)?
    var onInvalidKey: (() -> Void)?

    private let titleLabel = NSTextField(labelWithString: "No shortcut")
    private(set) var displayedBinding: HotkeyBinding?
    private(set) var isRecording = false

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        translatesAutoresizingMaskIntoConstraints = false
        wantsLayer = true
        layer?.cornerRadius = 8
        layer?.borderWidth = 1
        setAccessibilityElement(true)
        setAccessibilityRole(.button)
        setAccessibilityLabel("Global shortcut recorder")

        titleLabel.translatesAutoresizingMaskIntoConstraints = false
        titleLabel.alignment = .center
        titleLabel.font = NSFont.systemFont(ofSize: 13, weight: .medium)
        titleLabel.lineBreakMode = .byTruncatingTail
        titleLabel.maximumNumberOfLines = 1
        addSubview(titleLabel)
        NSLayoutConstraint.activate([
            titleLabel.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 14),
            titleLabel.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -14),
            titleLabel.centerYAnchor.constraint(equalTo: centerYAnchor),
        ])
        updateAppearance()
        updateDisplay()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    override var acceptsFirstResponder: Bool {
        true
    }

    override func becomeFirstResponder() -> Bool {
        needsDisplay = true
        return true
    }

    override func resignFirstResponder() -> Bool {
        if isRecording {
            cancelRecording()
        }
        needsDisplay = true
        return true
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        updateAppearance()
    }

    private func updateAppearance() {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            layer?.borderColor = NSColor.separatorColor.cgColor
            layer?.backgroundColor = isRecording
                ? NSColor.selectedContentBackgroundColor.withAlphaComponent(0.16).cgColor
                : NSColor.controlBackgroundColor.cgColor
        }
    }

    func setBinding(_ binding: HotkeyBinding?) {
        isRecording = false
        displayedBinding = binding
        updateDisplay()
        updateAppearance()
    }

    func beginRecording() {
        guard !isRecording else { return }
        isRecording = true
        titleLabel.stringValue = "Press shortcut…"
        titleLabel.textColor = .secondaryLabelColor
        setAccessibilityValue("Recording shortcut. Press a key combination or Escape to cancel.")
        updateAppearance()
    }

    func cancelRecording() {
        guard isRecording else { return }
        isRecording = false
        updateDisplay()
        updateAppearance()
        onCancel?()
    }

    private func updateDisplay() {
        let text = displayedBinding?.displayName ?? "No shortcut"
        titleLabel.stringValue = text
        titleLabel.textColor = .labelColor
        setAccessibilityValue(text)
        setAccessibilityHelp("Press Return or Space to record a new global shortcut. Escape cancels recording.")
    }

    override func mouseDown(with event: NSEvent) {
        window?.makeFirstResponder(self)
        beginRecording()
    }

    override func keyDown(with event: NSEvent) {
        if !handleKeyDown(event) {
            super.keyDown(with: event)
        }
    }

    /// Returns true when the event was consumed by the recorder.
    @discardableResult
    func handleKeyDown(_ event: NSEvent) -> Bool {
        if !isRecording {
            if event.keyCode == 36 || event.keyCode == 49 {
                beginRecording()
                return true
            }
            return false
        }
        if event.keyCode == 53 {
            cancelRecording()
            return true
        }
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        let modifiers = HotkeyPlanner.normalizedModifiers(UInt32(flags.rawValue))
        guard modifiers != 0,
              let binding = HotkeyPlanner.recorded(
                  keyCode: UInt32(event.keyCode),
                  modifiers: modifiers
              )
        else {
            onInvalidKey?()
            return true
        }
        isRecording = false
        displayedBinding = binding
        updateDisplay()
        updateAppearance()
        onRecord?(binding)
        return true
    }

    override func accessibilityPerformPress() -> Bool {
        beginRecording()
        return true
    }
}

protocol HotkeyControlling: AnyObject {
    var activeBinding: HotkeyBinding? { get }
    func update(binding: HotkeyBinding) -> HotkeyUpdateResult
    func resetToDefault() -> HotkeyUpdateResult
}

extension HotkeyManager: HotkeyControlling {}

final class SettingsWindowController: NSWindowController, NSWindowDelegate {
    let recorderView = ShortcutRecorderView(frame: .zero)
    let statusLabel = NSTextField(labelWithString: "")
    let resetButton = NSButton(title: "Reset to Default", target: nil, action: nil)
    let doneButton = NSButton(title: "Done", target: nil, action: nil)

    private let manager: HotkeyControlling
    private let store: HotkeyPreferenceStore
    private let onBindingChanged: (HotkeyBinding?) -> Void

    init(
        manager: HotkeyControlling,
        store: HotkeyPreferenceStore = HotkeyPreferenceStore(),
        onBindingChanged: @escaping (HotkeyBinding?) -> Void = { _ in }
    ) {
        self.manager = manager
        self.store = store
        self.onBindingChanged = onBindingChanged
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 460, height: 258),
            styleMask: [.titled, .closable],
            backing: .buffered,
            defer: false
        )
        window.title = "Keyriven Settings"
        window.isReleasedWhenClosed = false
        window.center()
        super.init(window: window)
        window.delegate = self
        buildInterface()
        configureCallbacks()
        refreshDisplay()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    private func buildInterface() {
        guard let content = window?.contentView else { return }

        let heading = NSTextField(labelWithString: "Global Shortcut")
        heading.translatesAutoresizingMaskIntoConstraints = false
        heading.font = NSFont.systemFont(ofSize: 16, weight: .semibold)
        heading.setAccessibilityRole(.staticText)
        content.addSubview(heading)

        let description = NSTextField(
            wrappingLabelWithString: "Choose the keyboard shortcut that opens Keyriven. "
                + "Press Return or Space here, then type a new combination with at least one modifier."
        )
        description.translatesAutoresizingMaskIntoConstraints = false
        description.font = NSFont.systemFont(ofSize: 12)
        description.textColor = .secondaryLabelColor
        description.maximumNumberOfLines = 3
        content.addSubview(description)

        recorderView.setContentHuggingPriority(.defaultLow, for: .horizontal)
        content.addSubview(recorderView)
        recorderView.setAccessibilityHelp(
            "Press Return or Space to record a new global shortcut. Escape cancels recording."
        )

        statusLabel.translatesAutoresizingMaskIntoConstraints = false
        statusLabel.font = NSFont.systemFont(ofSize: 12)
        statusLabel.textColor = .secondaryLabelColor
        statusLabel.lineBreakMode = .byWordWrapping
        statusLabel.maximumNumberOfLines = 2
        statusLabel.setAccessibilityLabel("Shortcut status")
        content.addSubview(statusLabel)

        resetButton.translatesAutoresizingMaskIntoConstraints = false
        resetButton.bezelStyle = .rounded
        resetButton.target = self
        resetButton.action = #selector(resetShortcut(_:))
        resetButton.setAccessibilityLabel("Reset shortcut to default")
        resetButton.toolTip = "Reset to the safe default shortcut"
        content.addSubview(resetButton)

        doneButton.translatesAutoresizingMaskIntoConstraints = false
        doneButton.bezelStyle = .rounded
        doneButton.target = self
        doneButton.action = #selector(closeSettings(_:))
        doneButton.keyEquivalent = "\r"
        doneButton.setAccessibilityLabel("Done")
        content.addSubview(doneButton)

        NSLayoutConstraint.activate([
            heading.topAnchor.constraint(equalTo: content.topAnchor, constant: 24),
            heading.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 24),
            heading.trailingAnchor.constraint(lessThanOrEqualTo: content.trailingAnchor, constant: -24),

            description.topAnchor.constraint(equalTo: heading.bottomAnchor, constant: 6),
            description.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            description.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -24),

            recorderView.topAnchor.constraint(equalTo: description.bottomAnchor, constant: 16),
            recorderView.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            recorderView.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -24),
            recorderView.heightAnchor.constraint(equalToConstant: 44),

            statusLabel.topAnchor.constraint(equalTo: recorderView.bottomAnchor, constant: 10),
            statusLabel.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            statusLabel.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -24),
            statusLabel.heightAnchor.constraint(greaterThanOrEqualToConstant: 18),

            resetButton.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            resetButton.bottomAnchor.constraint(equalTo: content.bottomAnchor, constant: -20),

            doneButton.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -24),
            doneButton.centerYAnchor.constraint(equalTo: resetButton.centerYAnchor),
            doneButton.widthAnchor.constraint(greaterThanOrEqualToConstant: 78),
        ])
    }

    private func configureCallbacks() {
        recorderView.onRecord = { [weak self] binding in
            self?.apply(binding)
        }
        recorderView.onInvalidKey = { [weak self] in
            self?.setStatus(
                "Include at least one modifier key (⌃, ⌥, ⇧, or ⌘).",
                error: true
            )
        }
    }

    func present() {
        refreshDisplay()
        statusLabel.stringValue = ""
        window?.center()
        showWindow(nil)
        window?.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    func refreshDisplay() {
        recorderView.setBinding(manager.activeBinding)
    }

    private func apply(_ binding: HotkeyBinding) {
        switch manager.update(binding: binding) {
        case .applied(let actual):
            store.save(actual)
            recorderView.setBinding(actual)
            setStatus("Shortcut updated to \(actual.displayName).", error: false)
            onBindingChanged(actual)
        case .conflict(let requested):
            let current = manager.activeBinding
            recorderView.setBinding(current)
            if let current = current {
                setStatus(
                    "\(requested.displayName) is already in use. Keeping \(current.displayName).",
                    error: true
                )
            } else {
                setStatus("\(requested.displayName) is already in use.", error: true)
            }
            onBindingChanged(current)
        case .unavailable:
            let current = manager.activeBinding
            recorderView.setBinding(current)
            setStatus(
                "Could not update the shortcut. Keeping \(current?.displayName ?? "No shortcut").",
                error: true
            )
            onBindingChanged(current)
        }
    }

    @objc func resetShortcut(_ sender: Any?) {
        store.reset()
        switch manager.resetToDefault() {
        case .applied(let actual):
            recorderView.setBinding(actual)
            setStatus("Reset to \(actual.displayName).", error: false)
            onBindingChanged(actual)
        case .conflict(let requested):
            let current = manager.activeBinding
            recorderView.setBinding(current)
            setStatus(
                "\(requested.displayName) is already in use. Keeping "
                    + "\(current?.displayName ?? "No shortcut").",
                error: true
            )
            onBindingChanged(current)
        case .unavailable:
            let current = manager.activeBinding
            recorderView.setBinding(current)
            setStatus(
                "Could not reset the shortcut. Keeping \(current?.displayName ?? "No shortcut").",
                error: true
            )
            onBindingChanged(current)
        }
    }

    @objc func closeSettings(_ sender: Any?) {
        close()
    }

    private func setStatus(_ text: String, error: Bool) {
        statusLabel.stringValue = text
        statusLabel.textColor = error ? .systemRed : .secondaryLabelColor
        statusLabel.setAccessibilityLabel("Shortcut status: \(text)")
        NSAccessibility.post(
            element: statusLabel,
            notification: .announcementRequested,
            userInfo: [
                .announcement: text,
                .priority: NSAccessibilityPriorityLevel.medium.rawValue,
            ]
        )
    }
}
