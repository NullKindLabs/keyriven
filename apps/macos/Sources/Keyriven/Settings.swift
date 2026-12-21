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
    let aiBaseURLField = NSTextField(frame: .zero)
    let aiModelField = NSTextField(frame: .zero)
    let aiKeyField = NSSecureTextField(frame: .zero)
    let aiSaveButton = NSButton(title: "Save AI Settings", target: nil, action: nil)
    let aiRemoveKeyButton = NSButton(title: "Remove Stored Key", target: nil, action: nil)
    let aiStatusLabel = NSTextField(labelWithString: "")

    private let manager: HotkeyControlling
    private let store: HotkeyPreferenceStore
    private let aiSettingsStore: AiSettingsStore
    private let aiSecretStore: AiSecretStoring
    private let aiEnvironment: [String: String]
    private let onBindingChanged: (HotkeyBinding?) -> Void

    init(
        manager: HotkeyControlling,
        store: HotkeyPreferenceStore = HotkeyPreferenceStore(),
        aiSettingsStore: AiSettingsStore = AiSettingsStore(),
        aiSecretStore: AiSecretStoring = KeychainAiSecretStore(),
        aiEnvironment: [String: String] = AiRuntimeEnvironment.values,
        onBindingChanged: @escaping (HotkeyBinding?) -> Void = { _ in }
    ) {
        self.manager = manager
        self.store = store
        self.aiSettingsStore = aiSettingsStore
        self.aiSecretStore = aiSecretStore
        self.aiEnvironment = aiEnvironment
        self.onBindingChanged = onBindingChanged
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 480, height: 610),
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

        let aiHeading = NSTextField(labelWithString: "AI Provider (BYOK, optional)")
        aiHeading.translatesAutoresizingMaskIntoConstraints = false
        aiHeading.font = NSFont.systemFont(ofSize: 16, weight: .semibold)
        aiHeading.setAccessibilityRole(.staticText)
        content.addSubview(aiHeading)

        let aiDescription = NSTextField(
            wrappingLabelWithString: "Ask ? questions on Enter. Uses any OpenAI-compatible endpoint. "
                + "The key is stored in Keychain or read from the environment; nothing is sent while typing."
        )
        aiDescription.translatesAutoresizingMaskIntoConstraints = false
        aiDescription.font = NSFont.systemFont(ofSize: 12)
        aiDescription.textColor = .secondaryLabelColor
        aiDescription.maximumNumberOfLines = 3
        content.addSubview(aiDescription)

        let baseLabel = NSTextField(labelWithString: "Base URL")
        baseLabel.translatesAutoresizingMaskIntoConstraints = false
        baseLabel.font = NSFont.systemFont(ofSize: 12)
        baseLabel.setAccessibilityRole(.staticText)
        content.addSubview(baseLabel)

        aiBaseURLField.translatesAutoresizingMaskIntoConstraints = false
        aiBaseURLField.placeholderString = "https://api.openai.com/v1"
        aiBaseURLField.setAccessibilityLabel("AI base URL")
        aiBaseURLField.setAccessibilityHelp("OpenAI-compatible base URL; /chat/completions is appended.")
        content.addSubview(aiBaseURLField)

        let modelLabel = NSTextField(labelWithString: "Model")
        modelLabel.translatesAutoresizingMaskIntoConstraints = false
        modelLabel.font = NSFont.systemFont(ofSize: 12)
        modelLabel.setAccessibilityRole(.staticText)
        content.addSubview(modelLabel)

        aiModelField.translatesAutoresizingMaskIntoConstraints = false
        aiModelField.placeholderString = "gpt-4o-mini"
        aiModelField.setAccessibilityLabel("AI model")
        aiModelField.setAccessibilityHelp("Model name sent to the configured AI provider.")
        content.addSubview(aiModelField)

        let keyLabel = NSTextField(labelWithString: "API key")
        keyLabel.translatesAutoresizingMaskIntoConstraints = false
        keyLabel.font = NSFont.systemFont(ofSize: 12)
        keyLabel.setAccessibilityRole(.staticText)
        content.addSubview(keyLabel)

        aiKeyField.translatesAutoresizingMaskIntoConstraints = false
        aiKeyField.setAccessibilityLabel("AI API key")
        aiKeyField.setAccessibilityHelp(
            "Paste a key to store it securely in Keychain. Stored keys are never shown again."
        )
        content.addSubview(aiKeyField)

        aiSaveButton.translatesAutoresizingMaskIntoConstraints = false
        aiSaveButton.bezelStyle = .rounded
        aiSaveButton.target = self
        aiSaveButton.action = #selector(saveAiSettings(_:))
        aiSaveButton.setAccessibilityLabel("Save AI settings")
        aiSaveButton.toolTip = "Save the AI endpoint, model and secure key"
        content.addSubview(aiSaveButton)

        aiRemoveKeyButton.translatesAutoresizingMaskIntoConstraints = false
        aiRemoveKeyButton.bezelStyle = .rounded
        aiRemoveKeyButton.target = self
        aiRemoveKeyButton.action = #selector(removeAiKey(_:))
        aiRemoveKeyButton.setAccessibilityLabel("Remove stored AI key")
        content.addSubview(aiRemoveKeyButton)

        aiStatusLabel.translatesAutoresizingMaskIntoConstraints = false
        aiStatusLabel.font = NSFont.systemFont(ofSize: 12)
        aiStatusLabel.textColor = .secondaryLabelColor
        aiStatusLabel.lineBreakMode = .byWordWrapping
        aiStatusLabel.maximumNumberOfLines = 3
        aiStatusLabel.setAccessibilityLabel("AI settings status")
        content.addSubview(aiStatusLabel)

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

            aiHeading.topAnchor.constraint(equalTo: statusLabel.bottomAnchor, constant: 20),
            aiHeading.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            aiHeading.trailingAnchor.constraint(lessThanOrEqualTo: content.trailingAnchor, constant: -24),

            aiDescription.topAnchor.constraint(equalTo: aiHeading.bottomAnchor, constant: 4),
            aiDescription.leadingAnchor.constraint(equalTo: aiHeading.leadingAnchor),
            aiDescription.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -24),

            baseLabel.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            baseLabel.widthAnchor.constraint(equalToConstant: 76),
            baseLabel.topAnchor.constraint(equalTo: aiDescription.bottomAnchor, constant: 14),
            aiBaseURLField.leadingAnchor.constraint(equalTo: baseLabel.trailingAnchor, constant: 8),
            aiBaseURLField.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -24),
            aiBaseURLField.centerYAnchor.constraint(equalTo: baseLabel.centerYAnchor),

            modelLabel.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            modelLabel.widthAnchor.constraint(equalToConstant: 76),
            modelLabel.topAnchor.constraint(equalTo: baseLabel.bottomAnchor, constant: 16),
            aiModelField.leadingAnchor.constraint(equalTo: modelLabel.trailingAnchor, constant: 8),
            aiModelField.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -24),
            aiModelField.centerYAnchor.constraint(equalTo: modelLabel.centerYAnchor),

            keyLabel.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            keyLabel.widthAnchor.constraint(equalToConstant: 76),
            keyLabel.topAnchor.constraint(equalTo: modelLabel.bottomAnchor, constant: 16),
            aiKeyField.leadingAnchor.constraint(equalTo: keyLabel.trailingAnchor, constant: 8),
            aiKeyField.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -24),
            aiKeyField.centerYAnchor.constraint(equalTo: keyLabel.centerYAnchor),

            aiSaveButton.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            aiSaveButton.topAnchor.constraint(equalTo: keyLabel.bottomAnchor, constant: 14),

            aiRemoveKeyButton.leadingAnchor.constraint(equalTo: aiSaveButton.trailingAnchor, constant: 8),
            aiRemoveKeyButton.centerYAnchor.constraint(equalTo: aiSaveButton.centerYAnchor),

            aiStatusLabel.topAnchor.constraint(equalTo: aiSaveButton.bottomAnchor, constant: 8),
            aiStatusLabel.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            aiStatusLabel.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -24),

            resetButton.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            resetButton.bottomAnchor.constraint(equalTo: content.bottomAnchor, constant: -20),
            resetButton.topAnchor.constraint(greaterThanOrEqualTo: aiStatusLabel.bottomAnchor, constant: 12),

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
        refreshAiDisplay()
        statusLabel.stringValue = ""
        window?.center()
        showWindow(nil)
        window?.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    func refreshDisplay() {
        recorderView.setBinding(manager.activeBinding)
    }

    func refreshAiDisplay() {
        let settings = aiSettingsStore.load()
        aiBaseURLField.stringValue = settings.baseURL
        aiModelField.stringValue = settings.model
        aiKeyField.stringValue = ""
        let config = AiConfigResolver.resolve(
            settings: settings,
            secretStore: aiSecretStore,
            environment: aiEnvironment
        )
        switch config.keySource {
        case .keyrivenEnvironment:
            aiKeyField.placeholderString = "Using KEYRIVEN_AI_API_KEY from the environment"
            setAiStatus(
                "API key: using environment variable KEYRIVEN_AI_API_KEY (overrides stored key).",
                error: false
            )
        case .openAIEnvironment:
            aiKeyField.placeholderString = "Using OPENAI_API_KEY from the environment"
            setAiStatus(
                "API key: using environment variable OPENAI_API_KEY (overrides stored key).",
                error: false
            )
        case .secureStore:
            aiKeyField.placeholderString = "Key stored securely in Keychain — type to replace"
            setAiStatus("API key: stored securely in Keychain.", error: false)
        case .missing:
            aiKeyField.placeholderString = "Paste API key (stored in Keychain)"
            setAiStatus(
                "API key: not set. Enter one here or set KEYRIVEN_AI_API_KEY.",
                error: false
            )
        }
    }

    @objc func saveAiSettings(_ sender: Any?) {
        let base = aiBaseURLField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        let model = aiModelField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        if let error = AiSettings.validateBaseURL(base) {
            setAiStatus(error, error: true)
            return
        }
        if let error = AiSettings.validateModel(model) {
            setAiStatus(error, error: true)
            return
        }
        let key = aiKeyField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        if !key.isEmpty {
            do {
                try aiSecretStore.saveKey(key)
            } catch {
                setAiStatus(
                    "Could not store the API key securely: \(error.localizedDescription)",
                    error: true
                )
                return
            }
        }
        aiSettingsStore.save(AiSettings(baseURL: base, model: model))
        aiKeyField.stringValue = ""
        refreshAiDisplay()
        setAiStatus("AI settings saved.", error: false)
    }

    @objc func removeAiKey(_ sender: Any?) {
        do {
            try aiSecretStore.deleteKey()
        } catch {
            setAiStatus(
                "Could not remove the stored API key: \(error.localizedDescription)",
                error: true
            )
            return
        }
        aiKeyField.stringValue = ""
        refreshAiDisplay()
        setAiStatus("Stored AI key removed.", error: false)
    }

    private func setAiStatus(_ text: String, error: Bool) {
        aiStatusLabel.stringValue = text
        aiStatusLabel.textColor = error ? .systemRed : .secondaryLabelColor
        aiStatusLabel.setAccessibilityLabel("AI settings status: \(text)")
        NSAccessibility.post(
            element: aiStatusLabel,
            notification: .announcementRequested,
            userInfo: [
                .announcement: text,
                .priority: NSAccessibilityPriorityLevel.medium.rawValue,
            ]
        )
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
