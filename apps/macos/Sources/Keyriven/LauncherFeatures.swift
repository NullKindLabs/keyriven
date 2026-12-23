import AppKit
import KeyrivenBridge

// MARK: - Local quicklink/snippet text configuration

enum LauncherTextConfig {
    static func parseQuicklinks(_ text: String) -> (items: [CoreQuicklink], error: String?) {
        var items: [CoreQuicklink] = []
        for (index, rawLine) in text.components(separatedBy: .newlines).enumerated() {
            let line = rawLine.trimmingCharacters(in: .whitespacesAndNewlines)
            if line.isEmpty || line.hasPrefix("#") {
                continue
            }
            let parts = line.split(separator: "|", omittingEmptySubsequences: false)
                .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            guard parts.count == 2 || parts.count == 3 else {
                return ([], "Line \(index + 1): quicklink must be 'Label | https://example.com' or 'Label | URL | alias'")
            }
            guard !parts[0].isEmpty else {
                return ([], "Line \(index + 1): quicklink label is empty")
            }
            let alias = parts.count == 3 ? parts[2].lowercased() : ""
            items.append(CoreQuicklink(label: parts[0], url: parts[1], alias: alias))
        }
        return (items, nil)
    }

    static func formatQuicklinks(_ quicklinks: [CoreQuicklink]) -> String {
        quicklinks.map { link in
            link.alias.isEmpty
                ? "\(link.label) | \(link.url)"
                : "\(link.label) | \(link.url) | \(link.alias)"
        }.joined(separator: "\n")
    }

    static func escapeSnippetText(_ text: String) -> String {
        var out = ""
        for ch in text {
            switch ch {
            case "\\": out += "\\\\"
            case "\n": out += "\\n"
            case "\t": out += "\\t"
            default: out.append(ch)
            }
        }
        return out
    }

    static func unescapeSnippetText(_ text: String) -> String {
        var out = ""
        var iterator = text.makeIterator()
        while let ch = iterator.next() {
            if ch == "\\" {
                if let next = iterator.next() {
                    switch next {
                    case "n": out.append("\n")
                    case "t": out.append("\t")
                    case "\\": out.append("\\")
                    default:
                        out.append("\\")
                        out.append(next)
                    }
                } else {
                    out.append("\\")
                }
            } else {
                out.append(ch)
            }
        }
        return out
    }

    static func parseSnippets(_ text: String) -> (items: [CoreSnippet], error: String?) {
        var items: [CoreSnippet] = []
        for (index, rawLine) in text.components(separatedBy: .newlines).enumerated() {
            let line = rawLine.trimmingCharacters(in: .whitespacesAndNewlines)
            if line.isEmpty || line.hasPrefix("#") {
                continue
            }
            guard let pipe = line.firstIndex(of: "|") else {
                return ([], "Line \(index + 1): snippet must be 'name | text'")
            }
            let name = line[..<pipe].trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            let rawText = line[line.index(after: pipe)...].trimmingCharacters(in: .whitespacesAndNewlines)
            guard !name.isEmpty else {
                return ([], "Line \(index + 1): snippet name is empty")
            }
            guard !rawText.isEmpty else {
                return ([], "Line \(index + 1): snippet text is empty")
            }
            items.append(CoreSnippet(name: name, text: unescapeSnippetText(rawText)))
        }
        return (items, nil)
    }

    static func formatSnippets(_ snippets: [CoreSnippet]) -> String {
        snippets.map { "\($0.name) | \(escapeSnippetText($0.text))" }.joined(separator: "\n")
    }
}

// MARK: - Clipboard monitoring (opt-in, local, text only)

struct ClipboardCaptureError: Error, LocalizedError, Equatable {
    let message: String

    var errorDescription: String? { message }
}

protocol PasteboardReading: AnyObject {
    var changeCount: Int { get }
    var types: [NSPasteboard.PasteboardType]? { get }
    func string(forType type: NSPasteboard.PasteboardType) -> String?
}

extension NSPasteboard: PasteboardReading {}

final class ClipboardMonitor {
    private let pasteboard: PasteboardReading
    private var timer: Timer?
    private var lastChangeCount: Int
    private(set) var isRunning = false
    var onText: ((String) -> Void)?

    init(pasteboard: PasteboardReading = NSPasteboard.general) {
        self.pasteboard = pasteboard
        self.lastChangeCount = pasteboard.changeCount
    }

    deinit {
        timer?.invalidate()
        timer = nil
    }

    static func isSensitive(types: [NSPasteboard.PasteboardType]) -> Bool {
        for type in types {
            let raw = type.rawValue.lowercased()
            if raw.contains("nspasteboard.concealed")
                || raw.contains("nspasteboard.transient")
                || raw.contains("nspasteboard.autogenerated")
                || raw.contains("password")
                || raw.contains("secret")
                || raw.contains("private")
            {
                return true
            }
        }
        return false
    }

    /// Explicit capture while the app is focused (also the permission-safe
    /// fallback when background capture is paused or unavailable).
    static func currentText(from pasteboard: PasteboardReading = NSPasteboard.general) -> Result<String, ClipboardCaptureError> {
        let types = pasteboard.types ?? []
        if isSensitive(types: types) {
            return .failure(ClipboardCaptureError(message: "Clipboard content is marked sensitive; not captured"))
        }
        guard let text = pasteboard.string(forType: .string),
              !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        else {
            return .failure(ClipboardCaptureError(message: "Clipboard has no plain text"))
        }
        return .success(text)
    }

    /// Start/stop the 0.5 s change-count timer based on opt-in + pause state.
    /// No polling occurs while disabled or paused.
    func configure(enabled: Bool, paused: Bool) {
        if enabled && !paused {
            start()
        } else {
            stop()
            if enabled && paused {
                lastChangeCount = pasteboard.changeCount
            }
        }
    }

    func start() {
        guard !isRunning else { return }
        isRunning = true
        lastChangeCount = pasteboard.changeCount
        let timer = Timer(timeInterval: 0.5, repeats: true) { [weak self] _ in
            self?.poll()
        }
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
    }

    func stop() {
        timer?.invalidate()
        timer = nil
        isRunning = false
        lastChangeCount = pasteboard.changeCount
    }

    func poll() {
        guard isRunning else { return }
        let current = pasteboard.changeCount
        guard current != lastChangeCount else { return }
        lastChangeCount = current
        let types = pasteboard.types ?? []
        guard !Self.isSensitive(types: types) else { return }
        guard let text = pasteboard.string(forType: .string),
              !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        else { return }
        onText?(text)
    }
}

// MARK: - Contextual action panel (Tab in results)

final class ContextActionPanelView: NSView {
    private let titleLabel = NSTextField(labelWithString: "")
    private let buttonStack = NSStackView()
    private var buttons: [NSButton] = []
    private(set) var actions: [CoreContextAction] = []
    private(set) var selectedIndex = 0
    var onAction: ((CoreContextAction) -> Void)?
    var onSelectionChanged: ((CoreContextAction) -> Void)?

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        translatesAutoresizingMaskIntoConstraints = false
        wantsLayer = true
        layer?.cornerRadius = 12
        layer?.borderWidth = 1
        isHidden = true
        setAccessibilityElement(true)
        setAccessibilityRole(.group)
        setAccessibilityLabel("Actions")

        titleLabel.translatesAutoresizingMaskIntoConstraints = false
        titleLabel.font = NSFont.systemFont(ofSize: 11.5, weight: .semibold)
        titleLabel.textColor = PaletteTheme.secondaryText
        titleLabel.lineBreakMode = .byTruncatingTail
        titleLabel.maximumNumberOfLines = 1
        addSubview(titleLabel)

        buttonStack.translatesAutoresizingMaskIntoConstraints = false
        buttonStack.orientation = .vertical
        buttonStack.alignment = .leading
        buttonStack.spacing = 4
        addSubview(buttonStack)

        NSLayoutConstraint.activate([
            titleLabel.topAnchor.constraint(equalTo: topAnchor, constant: 10),
            titleLabel.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 12),
            titleLabel.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -12),

            buttonStack.topAnchor.constraint(equalTo: titleLabel.bottomAnchor, constant: 6),
            buttonStack.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 8),
            buttonStack.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -8),
            buttonStack.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -8),
        ])

        updateAppearance()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        updateAppearance()
    }

    private func updateAppearance() {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            layer?.backgroundColor = PaletteTheme.cardBackground.cgColor
            layer?.borderColor = PaletteTheme.border.cgColor
            titleLabel.textColor = PaletteTheme.secondaryText
            for (index, button) in buttons.enumerated() {
                let selected = index == selectedIndex
                button.contentTintColor = selected ? PaletteTheme.accent : PaletteTheme.primaryText
            }
        }
    }

    var selectedButton: NSButton? {
        guard buttons.indices.contains(selectedIndex) else { return nil }
        return buttons[selectedIndex]
    }

    func show(title: String, actions: [CoreContextAction]) {
        self.actions = actions
        selectedIndex = 0
        titleLabel.stringValue = title
        for view in buttonStack.arrangedSubviews {
            buttonStack.removeArrangedSubview(view)
            view.removeFromSuperview()
        }
        buttons = []
        for (index, action) in actions.enumerated() {
            let button = NSButton(title: action.label, target: self, action: #selector(buttonPressed(_:)))
            button.translatesAutoresizingMaskIntoConstraints = false
            button.isBordered = false
            button.setButtonType(.momentaryChange)
            button.alignment = .left
            button.font = NSFont.systemFont(ofSize: 12.5, weight: .medium)
            button.tag = index
            button.setAccessibilityLabel(action.label)
            button.setAccessibilityHelp("Press Return to run \(action.label).")
            button.widthAnchor.constraint(greaterThanOrEqualToConstant: 190).isActive = true
            buttonStack.addArrangedSubview(button)
            buttons.append(button)
        }
        setAccessibilityLabel("Actions for \(title)")
        isHidden = false
        updateSelection(focus: false, announce: false)
        updateAppearance()
    }

    func hide() {
        isHidden = true
        actions = []
        buttons = []
        for view in buttonStack.arrangedSubviews {
            buttonStack.removeArrangedSubview(view)
            view.removeFromSuperview()
        }
    }

    func focusSelected() {
        guard let button = selectedButton else { return }
        window?.makeFirstResponder(button)
    }

    func moveSelection(by delta: Int) {
        guard !buttons.isEmpty else { return }
        let count = buttons.count
        selectedIndex = ((selectedIndex + delta) % count + count) % count
        updateSelection(focus: true, announce: true)
    }

    func activateSelected() {
        guard actions.indices.contains(selectedIndex) else { return }
        onAction?(actions[selectedIndex])
    }

    private func updateSelection(focus: Bool, announce: Bool) {
        updateAppearance()
        let action = actions.indices.contains(selectedIndex) ? actions[selectedIndex] : nil
        if focus, let button = selectedButton {
            window?.makeFirstResponder(button)
        }
        if let action = action {
            setAccessibilityValue("\(selectedIndex + 1) of \(actions.count): \(action.label)")
            if announce, let button = selectedButton {
                NSAccessibility.post(
                    element: button,
                    notification: .announcementRequested,
                    userInfo: [
                        .announcement: action.label,
                        .priority: NSAccessibilityPriorityLevel.medium.rawValue,
                    ]
                )
            }
            onSelectionChanged?(action)
        }
    }

    @objc private func buttonPressed(_ sender: NSButton) {
        guard actions.indices.contains(sender.tag) else { return }
        selectedIndex = sender.tag
        onAction?(actions[sender.tag])
    }
}

// MARK: - Launcher settings window (quicklinks and snippets)

final class LauncherSettingsWindowController: NSWindowController {
    private let core: KeyrivenCore
    private let onChanged: () -> Void
    let quicklinksTextView = NSTextView(frame: .zero)
    let snippetsTextView = NSTextView(frame: .zero)
    let statusLabel = NSTextField(labelWithString: "")
    let saveButton = NSButton(title: "Save Local Settings", target: nil, action: nil)

    init(core: KeyrivenCore, onChanged: @escaping () -> Void = {}) {
        self.core = core
        self.onChanged = onChanged
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 620, height: 560),
            styleMask: [.titled, .closable, .resizable],
            backing: .buffered,
            defer: false
        )
        window.title = "Snippets & Quicklinks"
        window.minSize = NSSize(width: 520, height: 420)
        window.isReleasedWhenClosed = false
        window.center()
        super.init(window: window)
        buildInterface()
        refreshFromCore()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    private func buildInterface() {
        guard let content = window?.contentView else { return }
        let stack = NSStackView()
        stack.translatesAutoresizingMaskIntoConstraints = false
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 8
        content.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: content.topAnchor, constant: 18),
            stack.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 20),
            stack.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -20),
            stack.bottomAnchor.constraint(equalTo: content.bottomAnchor, constant: -18),
        ])

        let note = NSTextField(
            wrappingLabelWithString: "Quicklinks open http/https URLs locally. Use one per line: Label | https://example.com | alias (alias optional, for example gh; user aliases win over launcher command shortcuts). "
                + "Snippets are plain text copied with !name; use {date} for today's date and \\n for newlines. Launcher commands: Clipboard History (cb or ~) and Snippets (sn or !). Nothing leaves this Mac."
        )
        note.font = NSFont.systemFont(ofSize: 12)
        note.textColor = .secondaryLabelColor
        stack.addArrangedSubview(note)

        stack.addArrangedSubview(makeHeading("Quicklinks"))
        let quicklinksScroll = makeTextScroll(quicklinksTextView, height: 110)
        stack.addArrangedSubview(quicklinksScroll)
        quicklinksScroll.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
        quicklinksTextView.setAccessibilityLabel("Quicklinks")
        quicklinksTextView.setAccessibilityHelp("One per line: Label | URL | optional alias.")

        stack.addArrangedSubview(makeHeading("Snippets"))
        let snippetsScroll = makeTextScroll(snippetsTextView, height: 150)
        stack.addArrangedSubview(snippetsScroll)
        snippetsScroll.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
        snippetsTextView.setAccessibilityLabel("Snippets")
        snippetsTextView.setAccessibilityHelp("One per line: name | text. Use {date} and \\n escapes.")

        saveButton.bezelStyle = .rounded
        saveButton.target = self
        saveButton.action = #selector(saveSettings(_:))
        saveButton.setAccessibilityLabel("Save snippets and quicklinks")
        stack.addArrangedSubview(saveButton)

        statusLabel.font = NSFont.systemFont(ofSize: 12)
        statusLabel.textColor = .secondaryLabelColor
        statusLabel.lineBreakMode = .byWordWrapping
        statusLabel.maximumNumberOfLines = 3
        statusLabel.setAccessibilityLabel("Launcher settings status")
        stack.addArrangedSubview(statusLabel)
    }

    private func makeHeading(_ text: String) -> NSTextField {
        let label = NSTextField(labelWithString: text)
        label.font = NSFont.systemFont(ofSize: 14, weight: .semibold)
        label.setAccessibilityRole(.staticText)
        return label
    }

    private func makeTextScroll(_ textView: NSTextView, height: CGFloat) -> NSScrollView {
        textView.isRichText = false
        textView.isAutomaticQuoteSubstitutionEnabled = false
        textView.isAutomaticDashSubstitutionEnabled = false
        textView.isAutomaticTextReplacementEnabled = false
        textView.font = NSFont.monospacedSystemFont(ofSize: 12, weight: .regular)
        textView.textContainerInset = NSSize(width: 6, height: 6)
        textView.isVerticallyResizable = true
        textView.autoresizingMask = [.width]
        textView.textContainer?.widthTracksTextView = true
        textView.frame = NSRect(x: 0, y: 0, width: 560, height: height)
        let scroll = NSScrollView()
        scroll.translatesAutoresizingMaskIntoConstraints = false
        scroll.hasVerticalScroller = true
        scroll.borderType = .bezelBorder
        scroll.documentView = textView
        scroll.heightAnchor.constraint(equalToConstant: height).isActive = true
        return scroll
    }

    func refreshFromCore() {
        let prefs = (try? core.personalization()) ?? CorePersonalization()
        quicklinksTextView.string = LauncherTextConfig.formatQuicklinks(prefs.quicklinks)
        snippetsTextView.string = LauncherTextConfig.formatSnippets(prefs.snippets)
    }

    func present() {
        refreshFromCore()
        statusLabel.stringValue = ""
        NSApp.activate(ignoringOtherApps: true)
        showWindow(nil)
        window?.makeKeyAndOrderFront(nil)
    }

    @objc func saveSettings(_ sender: Any?) {
        let (quicklinks, qlError) = LauncherTextConfig.parseQuicklinks(quicklinksTextView.string)
        if let qlError {
            setStatus(qlError, error: true)
            return
        }
        let (snippets, snError) = LauncherTextConfig.parseSnippets(snippetsTextView.string)
        if let snError {
            setStatus(snError, error: true)
            return
        }
        do {
            var prefs = try core.personalization()
            prefs.quicklinks = quicklinks
            prefs.snippets = snippets
            let saved = try core.setPersonalization(prefs)
            quicklinksTextView.string = LauncherTextConfig.formatQuicklinks(saved.quicklinks)
            snippetsTextView.string = LauncherTextConfig.formatSnippets(saved.snippets)
            onChanged()
            setStatus("Saved local snippets and quicklinks.", error: false)
        } catch {
            setStatus(error.localizedDescription, error: true)
        }
    }

    private func setStatus(_ text: String, error: Bool) {
        statusLabel.stringValue = text
        statusLabel.textColor = error ? .systemRed : .secondaryLabelColor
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

// MARK: - Clipboard history window (search, pin, clear, pause, bounds)

final class ClipboardHistoryWindowController: NSWindowController,
    NSTextFieldDelegate, NSTableViewDataSource, NSTableViewDelegate
{
    private let core: KeyrivenCore
    private let onChanged: () -> Void
    let enabledCheck = NSButton(checkboxWithTitle: "Save local clipboard history (opt-in, text only)", target: nil, action: nil)
    let pausedCheck = NSButton(checkboxWithTitle: "Pause clipboard capture", target: nil, action: nil)
    let retentionField = NSTextField(frame: .zero)
    let exclusionsTextView = NSTextView(frame: .zero)
    let searchField = NSTextField()
    let statusLabel = NSTextField(labelWithString: "")
    let summaryLabel = NSTextField(labelWithString: "")
    let captureButton = NSButton(title: "Capture Current Clipboard", target: nil, action: nil)
    let clearButton = NSButton(title: "Clear History", target: nil, action: nil)
    let applyButton = NSButton(title: "Save Clipboard Settings", target: nil, action: nil)
    private let tableView = NSTableView(frame: .zero)
    private var displayedEntries: [CoreClipboardEntry] = []

    init(core: KeyrivenCore, onChanged: @escaping () -> Void = {}) {
        self.core = core
        self.onChanged = onChanged
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 680, height: 660),
            styleMask: [.titled, .closable, .resizable],
            backing: .buffered,
            defer: false
        )
        window.title = "Clipboard History"
        window.minSize = NSSize(width: 560, height: 500)
        window.isReleasedWhenClosed = false
        window.center()
        super.init(window: window)
        buildInterface()
        refreshFromCore()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    private func buildInterface() {
        guard let content = window?.contentView else { return }
        let stack = NSStackView()
        stack.translatesAutoresizingMaskIntoConstraints = false
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 8
        content.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: content.topAnchor, constant: 16),
            stack.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 18),
            stack.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -18),
            stack.bottomAnchor.constraint(equalTo: content.bottomAnchor, constant: -16),
        ])

        let limitations = NSTextField(
            wrappingLabelWithString: "Local text only — never uploaded, logged, or sent over the network. "
                + "Unpinned entries expire after the configured retention window (1–365 days, default 7); pinned entries stay until unpinned or cleared. "
                + "Bounded to 100 entries, 64 KiB each and 1 MiB total. Clear History removes all saved entries, including pinned ones. "
                + "Clipboard content marked sensitive (password managers/transient markers) and exclusions are skipped. "
                + "Limitations: apps that do not mark secrets can still be copied; pause capture when copying secrets."
        )
        limitations.font = NSFont.systemFont(ofSize: 11.5)
        limitations.textColor = .secondaryLabelColor
        stack.addArrangedSubview(limitations)

        enabledCheck.target = self
        enabledCheck.action = #selector(settingsCheckChanged(_:))
        enabledCheck.setAccessibilityLabel("Save local clipboard history (opt-in, text only)")
        stack.addArrangedSubview(enabledCheck)
        pausedCheck.target = self
        pausedCheck.action = #selector(settingsCheckChanged(_:))
        pausedCheck.setAccessibilityLabel("Pause clipboard capture")
        stack.addArrangedSubview(pausedCheck)

        let retentionRow = NSStackView()
        retentionRow.orientation = .horizontal
        retentionRow.spacing = 8
        let retentionLabel = NSTextField(labelWithString: "Retention for unpinned entries (days, 1–365)")
        retentionLabel.font = NSFont.systemFont(ofSize: 12)
        retentionLabel.setAccessibilityRole(.staticText)
        retentionField.translatesAutoresizingMaskIntoConstraints = false
        retentionField.widthAnchor.constraint(equalToConstant: 64).isActive = true
        retentionField.setAccessibilityLabel("Clipboard retention days for unpinned entries")
        retentionField.setAccessibilityHelp("Enter a number from 1 to 365 days. Pinned entries are kept until unpinned or cleared.")
        retentionRow.addArrangedSubview(retentionLabel)
        retentionRow.addArrangedSubview(retentionField)
        stack.addArrangedSubview(retentionRow)

        let exclusionsLabel = NSTextField(labelWithString: "Clipboard exclusions (one substring per line)")
        exclusionsLabel.font = NSFont.systemFont(ofSize: 12)
        exclusionsLabel.setAccessibilityRole(.staticText)
        stack.addArrangedSubview(exclusionsLabel)
        exclusionsTextView.isRichText = false
        exclusionsTextView.font = NSFont.systemFont(ofSize: 12)
        exclusionsTextView.textContainerInset = NSSize(width: 5, height: 5)
        exclusionsTextView.isVerticallyResizable = true
        exclusionsTextView.autoresizingMask = [.width]
        exclusionsTextView.textContainer?.widthTracksTextView = true
        exclusionsTextView.frame = NSRect(x: 0, y: 0, width: 600, height: 54)
        exclusionsTextView.setAccessibilityLabel("Clipboard exclusions")
        exclusionsTextView.setAccessibilityHelp("One case-insensitive substring per line; matching clipboard text is not captured.")
        let exclusionsScroll = NSScrollView()
        exclusionsScroll.translatesAutoresizingMaskIntoConstraints = false
        exclusionsScroll.hasVerticalScroller = true
        exclusionsScroll.borderType = .bezelBorder
        exclusionsScroll.documentView = exclusionsTextView
        exclusionsScroll.heightAnchor.constraint(equalToConstant: 54).isActive = true
        stack.addArrangedSubview(exclusionsScroll)
        exclusionsScroll.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true

        let controlsRow = NSStackView()
        controlsRow.orientation = .horizontal
        controlsRow.spacing = 8
        applyButton.bezelStyle = .rounded
        applyButton.target = self
        applyButton.action = #selector(applySettings(_:))
        applyButton.setAccessibilityLabel("Save clipboard settings")
        captureButton.bezelStyle = .rounded
        captureButton.target = self
        captureButton.action = #selector(captureCurrent(_:))
        captureButton.setAccessibilityLabel("Capture current clipboard while Keyriven is focused")
        captureButton.toolTip = "Reads the clipboard only when you click, while Keyriven is focused."
        controlsRow.addArrangedSubview(applyButton)
        controlsRow.addArrangedSubview(captureButton)
        stack.addArrangedSubview(controlsRow)

        searchField.placeholderString = "Search local clipboard history"
        searchField.delegate = self
        searchField.setAccessibilityLabel("Search local clipboard history")
        searchField.translatesAutoresizingMaskIntoConstraints = false
        searchField.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
        stack.addArrangedSubview(searchField)

        summaryLabel.font = NSFont.systemFont(ofSize: 11.5)
        summaryLabel.textColor = .secondaryLabelColor
        summaryLabel.lineBreakMode = .byWordWrapping
        summaryLabel.maximumNumberOfLines = 2
        stack.addArrangedSubview(summaryLabel)

        let column = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("clipboard-entry"))
        column.resizingMask = .autoresizingMask
        column.width = 600
        tableView.addTableColumn(column)
        tableView.columnAutoresizingStyle = .lastColumnOnlyAutoresizingStyle
        tableView.frame = NSRect(x: 0, y: 0, width: 600, height: 230)
        tableView.autoresizingMask = [.width]
        tableView.headerView = nil
        tableView.rowHeight = 48
        tableView.selectionHighlightStyle = .none
        tableView.dataSource = self
        tableView.delegate = self
        tableView.setAccessibilityLabel("Local clipboard history entries")
        let tableScroll = NSScrollView()
        tableScroll.translatesAutoresizingMaskIntoConstraints = false
        tableScroll.hasVerticalScroller = true
        tableScroll.borderType = .bezelBorder
        tableScroll.documentView = tableView
        tableScroll.heightAnchor.constraint(greaterThanOrEqualToConstant: 230).isActive = true
        stack.addArrangedSubview(tableScroll)
        tableScroll.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true

        let footerRow = NSStackView()
        footerRow.orientation = .horizontal
        footerRow.spacing = 8
        clearButton.bezelStyle = .rounded
        clearButton.target = self
        clearButton.action = #selector(clearHistory(_:))
        clearButton.setAccessibilityLabel("Clear clipboard history")
        footerRow.addArrangedSubview(clearButton)
        stack.addArrangedSubview(footerRow)

        statusLabel.font = NSFont.systemFont(ofSize: 12)
        statusLabel.textColor = .secondaryLabelColor
        statusLabel.lineBreakMode = .byWordWrapping
        statusLabel.maximumNumberOfLines = 3
        statusLabel.setAccessibilityLabel("Clipboard history status")
        stack.addArrangedSubview(statusLabel)
    }

    func refreshFromCore() {
        let prefs = (try? core.personalization()) ?? CorePersonalization()
        enabledCheck.state = prefs.clipboardEnabled ? .on : .off
        pausedCheck.state = prefs.clipboardPaused ? .on : .off
        retentionField.stringValue = String(prefs.clipboardRetentionDays)
        exclusionsTextView.string = prefs.clipboardExclusions.joined(separator: "\n")
        reloadEntries()
    }

    func present() {
        refreshFromCore()
        statusLabel.stringValue = "Local only — nothing leaves this Mac."
        NSApp.activate(ignoringOtherApps: true)
        showWindow(nil)
        window?.makeKeyAndOrderFront(nil)
    }

    private func setStatus(_ text: String, error: Bool = false) {
        statusLabel.stringValue = text
        statusLabel.textColor = error ? .systemRed : .secondaryLabelColor
        NSAccessibility.post(
            element: statusLabel,
            notification: .announcementRequested,
            userInfo: [
                .announcement: text,
                .priority: NSAccessibilityPriorityLevel.medium.rawValue,
            ]
        )
    }

    private func parsedExclusions() -> [String] {
        var out: [String] = []
        for raw in exclusionsTextView.string.components(separatedBy: .newlines) {
            let item = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            if item.isEmpty { continue }
            if !out.contains(where: { $0.caseInsensitiveCompare(item) == .orderedSame }) {
                out.append(item)
            }
        }
        return out
    }

    private func applyClipboardPreferences(showStatus: Bool) {
        let retentionText = retentionField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let retentionDays = Int(retentionText), (1...365).contains(retentionDays) else {
            refreshFromCore()
            setStatus("Clipboard retention must be a whole number from 1 to 365 days.", error: true)
            return
        }
        do {
            var prefs = try core.personalization()
            prefs.clipboardEnabled = enabledCheck.state == .on
            prefs.clipboardPaused = pausedCheck.state == .on
            prefs.clipboardRetentionDays = retentionDays
            prefs.clipboardExclusions = parsedExclusions()
            let saved = try core.setPersonalization(prefs)
            enabledCheck.state = saved.clipboardEnabled ? .on : .off
            pausedCheck.state = saved.clipboardPaused ? .on : .off
            retentionField.stringValue = String(saved.clipboardRetentionDays)
            exclusionsTextView.string = saved.clipboardExclusions.joined(separator: "\n")
            onChanged()
            reloadEntries()
            if showStatus {
                setStatus("Clipboard settings saved locally.")
            }
        } catch {
            refreshFromCore()
            let message = error.localizedDescription
            setStatus(message, error: true)
        }
    }

    @objc private func settingsCheckChanged(_ sender: NSButton) {
        applyClipboardPreferences(showStatus: true)
    }

    @objc func applySettings(_ sender: Any?) {
        applyClipboardPreferences(showStatus: true)
    }

    @objc func captureCurrent(_ sender: Any?) {
        switch ClipboardMonitor.currentText() {
        case .failure(let error):
            setStatus(error.message, error: true)
        case .success(let text):
            let outcome = core.clipboardRecord(text: text, source: "manual", sensitive: false)
            setStatus(outcome.message, error: !outcome.recorded)
            if outcome.recorded {
                reloadEntries()
            }
        }
    }

    func controlTextDidChange(_ obj: Notification) {
        reloadEntries()
    }

    func reloadEntries() {
        let query = searchField.stringValue
        let list = (try? core.clipboardList(query: query)) ?? CoreClipboardList(
            enabled: false,
            paused: false,
            entries: [],
            totalBytes: 0,
            maxEntries: 100,
            maxItemBytes: 65_536,
            maxTotalBytes: 1_048_576,
            retentionDays: 7
        )
        displayedEntries = list.entries
        summaryLabel.stringValue = "\(list.entries.count) shown · \(list.totalBytes) bytes saved · cap \(list.maxEntries) entries / \(list.maxTotalBytes) bytes · retention \(list.retentionDays) days for unpinned"
        tableView.reloadData()
    }

    @objc private func clearHistory(_ sender: Any?) {
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "Clear clipboard history?"
        alert.informativeText = "This removes all saved clipboard entries, including pinned ones. It cannot be undone."
        alert.addButton(withTitle: "Clear")
        alert.addButton(withTitle: "Cancel")
        guard alert.runModal() == .alertFirstButtonReturn else { return }
        do {
            let count = try core.clipboardClear()
            reloadEntries()
            setStatus(count == 0 ? "Clipboard history was already empty." : "Cleared saved clipboard history.")
        } catch {
            setStatus("Could not clear clipboard history.", error: true)
        }
    }

    @objc private func copyEntry(_ sender: NSButton) {
        guard displayedEntries.indices.contains(sender.tag) else { return }
        SystemIntegration.copyToClipboard(displayedEntries[sender.tag].text)
        setStatus("Copied clipboard entry to the clipboard.")
    }

    @objc private func togglePin(_ sender: NSButton) {
        guard displayedEntries.indices.contains(sender.tag) else { return }
        let entry = displayedEntries[sender.tag]
        do {
            try core.clipboardPin(id: entry.id, pinned: !entry.pinned)
            reloadEntries()
            setStatus(entry.pinned ? "Unpinned clipboard entry." : "Pinned clipboard entry.")
        } catch {
            setStatus("Clipboard entry could not be updated.", error: true)
        }
    }

    @objc private func deleteEntry(_ sender: NSButton) {
        guard displayedEntries.indices.contains(sender.tag) else { return }
        let entry = displayedEntries[sender.tag]
        do {
            _ = try core.clipboardDelete(id: entry.id)
            reloadEntries()
            setStatus("Deleted clipboard entry.")
        } catch {
            setStatus("Clipboard entry could not be deleted.", error: true)
        }
    }

    func numberOfRows(in tableView: NSTableView) -> Int {
        displayedEntries.count
    }

    func tableView(_ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int) -> NSView? {
        guard displayedEntries.indices.contains(row) else { return nil }
        let entry = displayedEntries[row]
        let cell = NSTableCellView()
        let rowStack = NSStackView()
        rowStack.translatesAutoresizingMaskIntoConstraints = false
        rowStack.orientation = .horizontal
        rowStack.spacing = 8
        cell.addSubview(rowStack)
        NSLayoutConstraint.activate([
            rowStack.leadingAnchor.constraint(equalTo: cell.leadingAnchor, constant: 6),
            rowStack.trailingAnchor.constraint(equalTo: cell.trailingAnchor, constant: -6),
            rowStack.centerYAnchor.constraint(equalTo: cell.centerYAnchor),
        ])

        let textStack = NSStackView()
        textStack.orientation = .vertical
        textStack.alignment = .leading
        textStack.spacing = 1
        let title = NSTextField(labelWithString: entry.text
            .split(whereSeparator: { $0.isNewline })
            .map(String.init)
            .first(where: { !$0.trimmingCharacters(in: .whitespaces).isEmpty }) ?? "Clipboard item")
        title.font = NSFont.systemFont(ofSize: 12.5, weight: .medium)
        title.lineBreakMode = .byTruncatingTail
        title.maximumNumberOfLines = 1
        title.translatesAutoresizingMaskIntoConstraints = false
        title.widthAnchor.constraint(lessThanOrEqualToConstant: 380).isActive = true
        let subtitle = NSTextField(labelWithString: entry.pinned ? "Pinned · kept until unpinned or cleared" : "Local clipboard · \(entry.source)")
        subtitle.font = NSFont.systemFont(ofSize: 11)
        subtitle.textColor = .secondaryLabelColor
        textStack.addArrangedSubview(title)
        textStack.addArrangedSubview(subtitle)
        rowStack.addArrangedSubview(textStack)

        let copy = NSButton(title: "Copy", target: self, action: #selector(copyEntry(_:)))
        copy.bezelStyle = .rounded
        copy.tag = row
        copy.setAccessibilityLabel("Copy clipboard entry")
        rowStack.addArrangedSubview(copy)

        let pin = NSButton(title: entry.pinned ? "Unpin" : "Pin", target: self, action: #selector(togglePin(_:)))
        pin.bezelStyle = .rounded
        pin.tag = row
        pin.setAccessibilityLabel(entry.pinned ? "Unpin clipboard entry" : "Pin clipboard entry")
        rowStack.addArrangedSubview(pin)

        let delete = NSButton(title: "Delete", target: self, action: #selector(deleteEntry(_:)))
        delete.bezelStyle = .rounded
        delete.tag = row
        delete.setAccessibilityLabel("Delete clipboard entry")
        rowStack.addArrangedSubview(delete)
        return cell
    }
}
