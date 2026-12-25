import AppKit
import KeyrivenBridge

/// Owns the floating palette window and all native interaction. Every query is
/// routed through the shared Rust core; this type only renders its rows,
/// collects Spotlight candidates and performs native launch/copy actions.
final class LauncherController: NSObject, NSWindowDelegate, NSTextFieldDelegate {
    private let core: KeyrivenCore
    private let window: PaletteWindow
    private let background: PaletteBackgroundView
    let searchField = PaletteSearchField()
    private let rowsStack = NSStackView()
    private let rowViews: [ResultRowView]
    private let footerHintLabel = NSTextField(labelWithString: "")
    private let shortcutLabel = NSTextField(labelWithString: "")
    private let actionPanel = ContextActionPanelView(frame: .zero)
    private var contextResult: CoreResult?
    private var personalization: CorePersonalization
    private var clipboardMonitor: ClipboardMonitor?
    private let fileSearch: FileSearching
    private let aiClient: AiRequesting
    private let aiSecrets: AiSecretStoring
    private let aiSettings: AiSettingsStore
    private let aiEnvironment: () -> [String: String]

    private enum AiDisplayState {
        case idle
        case pending(UInt64, String)
        case answer(UInt64, String, String)
        case failure(UInt64, String, String)
    }

    /// Invoked when the built-in "Keyriven Monitor" launcher command is chosen.
    var onOpenMonitor: (() -> Void)?

    /// Optional coordinator providing native window snapshots and actions.
    weak var windowManager: WindowManagementCoordinator?

    /// Native open seam used by activation; tests can replace it to observe
    /// ordinary app/file launches without invoking NSWorkspace.
    var openPath: (String) -> Bool = { SystemIntegration.open(path: $0) }

    private var apps: [NativeApp] = []
    private var results: [CoreResult] = []
    private var selectedIndex = 0
    private var fileGeneration = 0
    private var fileDebounce: DispatchWorkItem?
    private var suppressTextChanges = false
    private var alertActive = false
    private var localKeyMonitor: Any?
    private var aiTracker = AiRequestTracker()
    private var aiTask: AiCancellable?
    private var aiState: AiDisplayState = .idle

    init(
        core: KeyrivenCore,
        apps: [NativeApp],
        fileSearch: FileSearching = SpotlightSearch(),
        aiClient: AiRequesting? = nil,
        aiSecrets: AiSecretStoring = KeychainAiSecretStore(),
        aiSettings: AiSettingsStore = AiSettingsStore(),
        aiEnvironment: @escaping () -> [String: String] = { AiRuntimeEnvironment.values }
    ) {
        self.core = core
        self.personalization = (try? core.personalization()) ?? CorePersonalization()
        self.fileSearch = fileSearch
        self.aiClient = aiClient ?? AiClient()
        self.aiSecrets = aiSecrets
        self.aiSettings = aiSettings
        self.aiEnvironment = aiEnvironment
        let catalog = LauncherController.catalogWithMonitorCommand(apps)
        self.apps = catalog
        let paletteWindow = PaletteWindow(
            contentRect: NSRect(origin: .zero, size: PaletteTheme.paletteSize),
            styleMask: [.borderless, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        paletteWindow.isOpaque = false
        paletteWindow.backgroundColor = .clear
        paletteWindow.hasShadow = true
        paletteWindow.level = .floating
        paletteWindow.collectionBehavior = [
            .canJoinAllSpaces,
            .fullScreenAuxiliary,
            .transient,
            .ignoresCycle,
        ]
        paletteWindow.isMovableByWindowBackground = false
        paletteWindow.isReleasedWhenClosed = false
        paletteWindow.title = "Keyriven"
        self.window = paletteWindow
        self.background = PaletteBackgroundView(frame: NSRect(origin: .zero, size: PaletteTheme.paletteSize))
        self.rowViews = (0..<PaletteTheme.rowCount).map { _ in ResultRowView(frame: .zero) }
        super.init()

        window.delegate = self
        buildInterface()
        installLocalKeyMonitor()
        try? core.setCatalog(catalog.map(\.coreApp))
        actionPanel.onAction = { [weak self] action in
            self?.handleContextAction(action)
        }
        let monitor = ClipboardMonitor()
        monitor.onText = { [weak self] text in
            self?.recordCapturedClipboard(text)
        }
        clipboardMonitor = monitor
        monitor.configure(
            enabled: personalization.clipboardEnabled,
            paused: personalization.clipboardPaused
        )
        applyRows()
        updateFooter()
    }

    deinit {
        if let monitor = localKeyMonitor {
            NSEvent.removeMonitor(monitor)
        }
        fileDebounce?.cancel()
        fileSearch.cancel()
        aiTask?.cancel()
        clipboardMonitor?.stop()
    }

    // MARK: - Construction

    private func buildInterface() {
        background.autoresizingMask = [.width, .height]
        window.contentView = background

        // Search-first 64 px header.
        let header = NSView()
        header.translatesAutoresizingMaskIntoConstraints = false
        background.addSubview(header)

        let magnifier = NSImageView()
        magnifier.translatesAutoresizingMaskIntoConstraints = false
        let symbolConfiguration = NSImage.SymbolConfiguration(pointSize: 17, weight: .medium)
        magnifier.image = NSImage(systemSymbolName: "magnifyingglass", accessibilityDescription: nil)?
            .withSymbolConfiguration(symbolConfiguration)
        magnifier.contentTintColor = PaletteTheme.secondaryText
        magnifier.imageScaling = .scaleProportionallyUpOrDown
        header.addSubview(magnifier)

        searchField.translatesAutoresizingMaskIntoConstraints = false
        searchField.isBordered = false
        searchField.drawsBackground = false
        searchField.focusRingType = .none
        searchField.font = PaletteTheme.font(22, weight: .regular)
        searchField.textColor = PaletteTheme.primaryText
        searchField.placeholderAttributedString = NSAttributedString(
            string: "Search apps, files, and = math",
            attributes: [
                .font: PaletteTheme.font(22, weight: .regular),
                .foregroundColor: PaletteTheme.placeholderText,
            ]
        )
        searchField.delegate = self
        searchField.setAccessibilityLabel("Search apps, files, and calculations")
        searchField.setAccessibilityHelp(
            "Type to search. Use Up and Down arrows to choose a result. Return opens or copies. Escape closes."
        )
        searchField.onNavigate = { [weak self] delta in self?.moveSelection(by: delta) }
        searchField.onActivate = { [weak self] in self?.activateSelected() }
        header.addSubview(searchField)

        let headerSeparator = HairlineView(color: PaletteTheme.divider)
        background.addSubview(headerSeparator)

        rowsStack.translatesAutoresizingMaskIntoConstraints = false
        rowsStack.orientation = .vertical
        rowsStack.alignment = .leading
        rowsStack.distribution = .fill
        rowsStack.spacing = 0
        background.addSubview(rowsStack)

        for row in rowViews {
            row.onActivate = { [weak self] result in self?.activateFromClick(result) }
            rowsStack.addArrangedSubview(row)
            NSLayoutConstraint.activate([
                row.heightAnchor.constraint(equalToConstant: PaletteTheme.rowHeight),
                row.widthAnchor.constraint(equalTo: rowsStack.widthAnchor),
            ])
        }

        // Minimal contextual footer with a visible active shortcut.
        let footer = NSView()
        footer.translatesAutoresizingMaskIntoConstraints = false
        background.addSubview(footer)

        let footerSeparator = HairlineView(color: PaletteTheme.divider)
        footer.addSubview(footerSeparator)

        footerHintLabel.translatesAutoresizingMaskIntoConstraints = false
        footerHintLabel.lineBreakMode = .byTruncatingTail
        footerHintLabel.maximumNumberOfLines = 1
        footerHintLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        footer.addSubview(footerHintLabel)

        let badge = BadgeView()
        footer.addSubview(badge)

        shortcutLabel.translatesAutoresizingMaskIntoConstraints = false
        shortcutLabel.font = PaletteTheme.monospacedFont(11, weight: .semibold)
        shortcutLabel.textColor = PaletteTheme.accentText
        shortcutLabel.alignment = .center
        shortcutLabel.isBordered = false
        shortcutLabel.drawsBackground = false
        shortcutLabel.lineBreakMode = .byTruncatingTail
        shortcutLabel.stringValue = "…"
        badge.addSubview(shortcutLabel)

        NSLayoutConstraint.activate([
            header.topAnchor.constraint(equalTo: background.topAnchor),
            header.leadingAnchor.constraint(equalTo: background.leadingAnchor),
            header.trailingAnchor.constraint(equalTo: background.trailingAnchor),
            header.heightAnchor.constraint(equalToConstant: PaletteTheme.headerHeight),

            magnifier.leadingAnchor.constraint(equalTo: header.leadingAnchor, constant: 22),
            magnifier.centerYAnchor.constraint(equalTo: header.centerYAnchor),
            magnifier.widthAnchor.constraint(equalToConstant: 20),
            magnifier.heightAnchor.constraint(equalToConstant: 20),

            searchField.leadingAnchor.constraint(equalTo: magnifier.trailingAnchor, constant: 12),
            searchField.trailingAnchor.constraint(equalTo: header.trailingAnchor, constant: -22),
            searchField.centerYAnchor.constraint(equalTo: header.centerYAnchor),
            searchField.heightAnchor.constraint(equalToConstant: 32),

            headerSeparator.topAnchor.constraint(equalTo: header.bottomAnchor),
            headerSeparator.leadingAnchor.constraint(equalTo: background.leadingAnchor),
            headerSeparator.trailingAnchor.constraint(equalTo: background.trailingAnchor),
            headerSeparator.heightAnchor.constraint(equalToConstant: 1),

            rowsStack.topAnchor.constraint(equalTo: headerSeparator.bottomAnchor),
            rowsStack.leadingAnchor.constraint(equalTo: background.leadingAnchor),
            rowsStack.trailingAnchor.constraint(equalTo: background.trailingAnchor),
            rowsStack.heightAnchor.constraint(
                equalToConstant: CGFloat(PaletteTheme.rowCount) * PaletteTheme.rowHeight
            ),

            footer.topAnchor.constraint(equalTo: rowsStack.bottomAnchor),
            footer.leadingAnchor.constraint(equalTo: background.leadingAnchor),
            footer.trailingAnchor.constraint(equalTo: background.trailingAnchor),
            footer.bottomAnchor.constraint(equalTo: background.bottomAnchor),
            footer.heightAnchor.constraint(equalToConstant: PaletteTheme.footerHeight),

            footerSeparator.topAnchor.constraint(equalTo: footer.topAnchor),
            footerSeparator.leadingAnchor.constraint(equalTo: footer.leadingAnchor),
            footerSeparator.trailingAnchor.constraint(equalTo: footer.trailingAnchor),
            footerSeparator.heightAnchor.constraint(equalToConstant: 1),

            footerHintLabel.leadingAnchor.constraint(equalTo: footer.leadingAnchor, constant: 18),
            footerHintLabel.centerYAnchor.constraint(equalTo: footer.centerYAnchor, constant: 0.5),
            footerHintLabel.trailingAnchor.constraint(lessThanOrEqualTo: badge.leadingAnchor, constant: -10),

            badge.trailingAnchor.constraint(equalTo: footer.trailingAnchor, constant: -14),
            badge.centerYAnchor.constraint(equalTo: footer.centerYAnchor, constant: 0.5),
            badge.heightAnchor.constraint(equalToConstant: 23),

            shortcutLabel.leadingAnchor.constraint(equalTo: badge.leadingAnchor, constant: 9),
            shortcutLabel.trailingAnchor.constraint(equalTo: badge.trailingAnchor, constant: -9),
            shortcutLabel.centerYAnchor.constraint(equalTo: badge.centerYAnchor),
        ])

        background.addSubview(actionPanel)
        NSLayoutConstraint.activate([
            actionPanel.trailingAnchor.constraint(equalTo: background.trailingAnchor, constant: -16),
            actionPanel.bottomAnchor.constraint(equalTo: footer.topAnchor, constant: -8),
            actionPanel.widthAnchor.constraint(equalToConstant: 236),
        ])

        window.initialFirstResponder = searchField
    }

    var isActionPanelVisible: Bool {
        !actionPanel.isHidden
    }

    var currentContextActions: [CoreContextAction] {
        actionPanel.actions
    }

    private func installLocalKeyMonitor() {
        // Local monitor (never a global tap): keyboard navigation stays
        // reliable while the field editor is first responder, independent of
        // field-editor command selector names. IME composition is untouched.
        localKeyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self = self, self.window.isVisible else { return event }
            return self.handleLocalKeyDown(event)
        }
    }

    /// Handle one local key event. Returns nil when consumed.
    func handleLocalKeyDown(_ event: NSEvent) -> NSEvent? {
        guard window.isVisible else { return event }
        guard event.window === window
            || NSApp.keyWindow === window
            || event.windowNumber == window.windowNumber
        else {
            return event
        }
        if let editor = searchField.currentEditor() as? NSTextView, editor.hasMarkedText() {
            return event
        }
        if !actionPanel.isHidden {
            return handleActionPanelKey(event)
        }
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        let characters = event.charactersIgnoringModifiers?.lowercased() ?? ""
        if flags.contains(.command), characters == "q" {
            NSApp.terminate(nil)
            return nil
        }
        if flags == .control {
            if characters == "n" {
                moveSelection(by: 1)
                return nil
            }
            if characters == "p" {
                moveSelection(by: -1)
                return nil
            }
        }
        switch event.keyCode {
        case 53: // escape
            hidePalette()
            return nil
        case 48: // tab opens the contextual action panel for the selected result
            openContextActionPanel()
            return nil
        case 125: // down
            moveSelection(by: 1)
            return nil
        case 126: // up
            moveSelection(by: -1)
            return nil
        case 36, 76: // return / keypad enter
            activateSelected()
            return nil
        case 116: // page up
            moveSelection(by: -5)
            return nil
        case 121: // page down
            moveSelection(by: 5)
            return nil
        default:
            return event
        }
    }

    private func handleActionPanelKey(_ event: NSEvent) -> NSEvent? {
        let modifiers = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        switch event.keyCode {
        case 53: // escape
            closeActionPanel()
            return nil
        case 48, 124: // tab / right
            actionPanel.moveSelection(by: modifiers.contains(.shift) ? -1 : 1)
            return nil
        case 123, 126: // left / up
            actionPanel.moveSelection(by: -1)
            return nil
        case 125: // down
            actionPanel.moveSelection(by: 1)
            return nil
        case 36, 76: // return / keypad enter
            actionPanel.activateSelected()
            return nil
        default:
            // Typing or any other shortcut closes the panel and continues in
            // the query field (no swallowed keystrokes).
            closeActionPanel()
            return event
        }
    }

    func openContextActionPanel() {
        guard let result = selectedResult, result.actionable else { return }
        let actions: [CoreContextAction]
        if result.resultKind == .window {
            let wmActions = (try? core.wmContextActions(windowId: result.value)) ?? []
            actions = wmActions.filter(\.enabled).map {
                CoreContextAction(id: $0.id, label: $0.label, kind: $0.kind)
            }
        } else {
            actions = core.contextActions(for: result, favorite: isFavorite(result))
        }
        guard !actions.isEmpty else {
            NSSound.beep()
            return
        }
        contextResult = result
        actionPanel.show(title: result.title, actions: actions)
        actionPanel.focusSelected()
        updateFooter()
    }

    func closeActionPanel(refocus: Bool = true) {
        guard !actionPanel.isHidden else {
            contextResult = nil
            return
        }
        actionPanel.hide()
        contextResult = nil
        if refocus, window.isVisible {
            window.makeFirstResponder(searchField)
        }
        updateFooter()
    }

    private func handleContextAction(_ action: CoreContextAction) {
        guard let result = contextResult else { return }
        performContextAction(action, for: result)
    }

    private func favoriteKey(for result: CoreResult) -> String? {
        switch result.resultKind {
        case .app, .quicklink:
            return result.value.isEmpty ? nil : result.value
        case .snippet:
            let prefix = "snippet:"
            return result.id.hasPrefix(prefix) ? String(result.id.dropFirst(prefix.count)) : nil
        default:
            return nil
        }
    }

    private func favoriteKind(for result: CoreResult) -> String? {
        switch result.resultKind {
        case .app: return "app"
        case .quicklink: return "quicklink"
        case .snippet: return "snippet"
        default: return nil
        }
    }

    private func isFavorite(_ result: CoreResult) -> Bool {
        guard let kind = favoriteKind(for: result), let key = favoriteKey(for: result) else {
            return false
        }
        return personalization.favorites.contains { $0.kind == kind && $0.key == key }
    }

    private func performContextAction(_ action: CoreContextAction, for result: CoreResult) {
        closeActionPanel(refocus: false)
        switch action.kind {
        case "open_app", "open_file":
            let opened: Bool
            if result.isMonitorCommand {
                opened = onOpenMonitor != nil
                onOpenMonitor?()
            } else {
                opened = openPath(result.value)
            }
            if opened {
                core.recordUse(for: result)
                hidePalette()
            } else {
                presentOpenFailure(for: result)
            }
        case "reveal_file":
            NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: result.value)])
            hidePalette()
        case "copy_path", "copy", "copy_url":
            SystemIntegration.copyToClipboard(result.value)
            hidePalette()
        case "open_url":
            guard let url = URL(string: result.value),
                  let scheme = url.scheme?.lowercased(),
                  scheme == "http" || scheme == "https",
                  NSWorkspace.shared.open(url)
            else {
                presentOpenFailure(for: result)
                return
            }
            hidePalette()
        case "preview":
            previewText(result.value, title: result.title)
        case "add_favorite", "remove_favorite":
            toggleFavorite(result)
        case "open_command":
            openCommand(result)
        case "pin_clipboard", "unpin_clipboard":
            guard let id = clipboardEntryID(result) else { return }
            do {
                try core.clipboardPin(id: id, pinned: action.kind == "pin_clipboard")
                refreshForCurrentQuery(preservingSelection: true)
                if window.isVisible {
                    window.makeFirstResponder(searchField)
                }
                announceContextMessage(
                    action.kind == "pin_clipboard" ? "Pinned clipboard entry" : "Unpinned clipboard entry"
                )
            } catch {
                announceContextMessage("Clipboard entry could not be updated")
            }
        case "delete_clipboard":
            guard let id = clipboardEntryID(result) else { return }
            do {
                _ = try core.clipboardDelete(id: id)
                refreshForCurrentQuery(preservingSelection: false)
                if window.isVisible {
                    window.makeFirstResponder(searchField)
                }
                announceContextMessage("Deleted clipboard entry")
            } catch {
                announceContextMessage("Clipboard entry could not be deleted")
            }
        case "clear_clipboard":
            confirmClearClipboardHistory()
        case "focus_window", "minimize_window", "close_window",
             "snap_left", "snap_right", "snap_top", "snap_bottom",
             "snap_top_left", "snap_top_right", "snap_bottom_left", "snap_bottom_right",
             "maximize", "center", "restore", "next_monitor":
            guard result.resultKind == .window else { return }
            if let error = windowManager?.performAction(windowId: result.value, action: action.kind) {
                presentWindowActionFailure(error)
            } else {
                hidePalette()
            }
        default:
            break
        }
    }

    private func presentWindowActionFailure(_ message: String) {
        alertActive = true
        defer {
            alertActive = false
            if window.isVisible {
                NSApp.activate(ignoringOtherApps: true)
                window.makeKeyAndOrderFront(nil)
                window.makeFirstResponder(searchField)
            }
        }
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "Window action unavailable"
        alert.informativeText = message
        alert.addButton(withTitle: "OK")
        alert.runModal()
    }

    private func clipboardEntryID(_ result: CoreResult) -> String? {
        let prefix = "clipboard:"
        guard result.id.hasPrefix(prefix) else { return nil }
        return String(result.id.dropFirst(prefix.count))
    }

    private func announceContextMessage(_ text: String) {
        NSAccessibility.post(
            element: searchField,
            notification: .announcementRequested,
            userInfo: [
                .announcement: text,
                .priority: NSAccessibilityPriorityLevel.medium.rawValue,
            ]
        )
    }

    private func openCommand(_ result: CoreResult) {
        guard result.resultKind == .command, !result.value.isEmpty else { return }
        closeActionPanel(refocus: false)
        suppressTextChanges = true
        searchField.stringValue = result.value
        suppressTextChanges = false
        refreshForCurrentQuery(preservingSelection: false)
        core.recordUse(for: result)
        window.makeFirstResponder(searchField)
        if let editor = searchField.currentEditor() as? NSTextView {
            editor.selectedRange = NSRange(location: (editor.string as NSString).length, length: 0)
        }
        announceContextMessage("Opened \(result.title)")
    }

    private func confirmClearClipboardHistory() {
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "Clear clipboard history?"
        alert.informativeText =
            "This removes all saved clipboard entries, including pinned ones, from this Mac. This cannot be undone."
        alert.addButton(withTitle: "Clear")
        alert.addButton(withTitle: "Cancel")
        alertActive = true
        defer {
            alertActive = false
            if window.isVisible {
                NSApp.activate(ignoringOtherApps: true)
                window.makeKeyAndOrderFront(nil)
                window.makeFirstResponder(searchField)
            }
        }
        guard alert.runModal() == .alertFirstButtonReturn else { return }
        do {
            let cleared = try core.clipboardClear()
            refreshForCurrentQuery(preservingSelection: false)
            announceContextMessage(
                cleared == 0 ? "Clipboard history was already empty" : "Cleared clipboard history"
            )
        } catch {
            announceContextMessage("Clipboard history could not be cleared")
        }
    }

    private func toggleFavorite(_ result: CoreResult) {
        guard let kind = favoriteKind(for: result), let key = favoriteKey(for: result) else {
            return
        }
        do {
            let outcome = try core.toggleFavorite(kind: kind, key: key)
            personalization = outcome.personalization
            refreshForCurrentQuery(preservingSelection: true)
            if window.isVisible {
                window.makeFirstResponder(searchField)
            }
            announceSelection()
        } catch {
            let alert = NSAlert()
            alert.alertStyle = .warning
            alert.messageText = "Could not update favorites"
            alert.informativeText = error.localizedDescription
            alert.addButton(withTitle: "OK")
            alertActive = true
            _ = alert.runModal()
            alertActive = false
            if window.isVisible {
                NSApp.activate(ignoringOtherApps: true)
                window.makeKeyAndOrderFront(nil)
                window.makeFirstResponder(searchField)
            }
        }
    }

    private func previewText(_ text: String, title: String) {
        let alert = NSAlert()
        alert.alertStyle = .informational
        alert.messageText = title
        alert.informativeText = "Full text preview (local only)."
        let scroll = NSScrollView(frame: NSRect(x: 0, y: 0, width: 440, height: 190))
        scroll.hasVerticalScroller = true
        scroll.borderType = .bezelBorder
        let textView = NSTextView(frame: NSRect(x: 0, y: 0, width: 440, height: 190))
        textView.isEditable = false
        textView.isSelectable = true
        textView.drawsBackground = true
        textView.font = NSFont.systemFont(ofSize: 12)
        textView.string = text
        textView.setAccessibilityLabel("Full text preview")
        scroll.documentView = textView
        alert.accessoryView = scroll
        alert.addButton(withTitle: "Copy")
        alert.addButton(withTitle: "Close")
        alertActive = true
        defer {
            alertActive = false
            if window.isVisible {
                NSApp.activate(ignoringOtherApps: true)
                window.makeKeyAndOrderFront(nil)
                window.makeFirstResponder(searchField)
            }
        }
        if alert.runModal() == .alertFirstButtonReturn {
            SystemIntegration.copyToClipboard(text)
            hidePalette()
        }
    }

    // MARK: - Public lifecycle

    var isVisible: Bool {
        window.isVisible
    }

    var paletteWindow: NSWindow {
        window
    }

    var currentResultIDs: [String] {
        results.map(\.id)
    }

    var currentResults: [CoreResult] {
        results
    }

    var resultRowsForTesting: [ResultRowView] {
        rowViews
    }

    var footerHintText: String {
        footerHintLabel.attributedStringValue.string
    }

    var selectedIndexForTesting: Int {
        selectedIndex
    }

    var selectedResultID: String? {
        selectedResult?.id
    }

    static func catalogWithMonitorCommand(_ apps: [NativeApp]) -> [NativeApp] {
        var catalog = apps.filter {
            $0.id != NativeApp.monitorCommandID && $0.id != NativeApp.applicationsCommandID
        }
        if catalog.isEmpty {
            catalog.append(.applicationsCommand)
        }
        catalog.append(.monitorCommand)
        return catalog
    }

    func setApps(_ apps: [NativeApp]) {
        self.apps = Self.catalogWithMonitorCommand(apps)
        do {
            try core.setCatalog(self.apps.map(\.coreApp))
        } catch {
            // Keep the previous catalog in the core; the next query still works.
        }
        if window.isVisible {
            refreshForCurrentQuery(preservingSelection: true)
        }
    }

    func setShortcut(_ binding: HotkeyBinding?) {
        if let binding = binding {
            shortcutLabel.stringValue = binding.displayName
            shortcutLabel.textColor = PaletteTheme.accentText
            shortcutLabel.toolTip = "Global shortcut: \(binding.displayName)"
            shortcutLabel.setAccessibilityLabel("Global shortcut \(binding.displayName)")
        } else {
            shortcutLabel.stringValue = "No shortcut"
            shortcutLabel.textColor = PaletteTheme.secondaryText
            shortcutLabel.toolTip = "No global shortcut was available. Open Keyriven from Applications."
            shortcutLabel.setAccessibilityLabel("No global shortcut available")
        }
    }

    func reloadPersonalization() {
        personalization = (try? core.personalization()) ?? personalization
        clipboardMonitor?.configure(
            enabled: personalization.clipboardEnabled,
            paused: personalization.clipboardPaused
        )
        closeActionPanel(refocus: false)
        if window.isVisible {
            refreshForCurrentQuery(preservingSelection: true)
        }
    }

    private func recordCapturedClipboard(_ text: String) {
        let outcome = core.clipboardRecord(text: text, source: "macos", sensitive: false)
        guard outcome.recorded, window.isVisible, searchField.stringValue.hasPrefix("~") else {
            return
        }
        refreshForCurrentQuery(preservingSelection: true)
    }

    func toggle() {
        if window.isVisible {
            hidePalette()
        } else {
            showPalette()
        }
    }

    func showPalette() {
        closeActionPanel(refocus: false)
        if window.isVisible {
            activateAndFocusPalette()
            return
        }
        suppressTextChanges = true
        searchField.stringValue = ""
        suppressTextChanges = false
        if let wm = windowManager, wm.settingsAndDefaults()?.settings.enabled == true {
            _ = wm.refreshSnapshot()
        }
        centerOnActiveScreen()
        refreshForCurrentQuery(preservingSelection: false)
        activateAndFocusPalette()
    }

    private func activateAndFocusPalette() {
        NSApp.activate(ignoringOtherApps: true)
        window.makeKeyAndOrderFront(nil)
        window.makeFirstResponder(searchField)
        DispatchQueue.main.async { [weak self] in
            guard let self = self, self.window.isVisible else { return }
            self.window.makeFirstResponder(self.searchField)
        }
    }

    func hidePalette() {
        guard window.isVisible else { return }
        closeActionPanel(refocus: false)
        cancelFileSearch()
        invalidateAi()
        window.orderOut(nil)
        suppressTextChanges = true
        searchField.stringValue = ""
        suppressTextChanges = false
        results = []
        selectedIndex = 0
        applyRows()
    }

    func shutdown() {
        cancelFileSearch()
        invalidateAi()
        clipboardMonitor?.stop()
        closeActionPanel(refocus: false)
        if let monitor = localKeyMonitor {
            NSEvent.removeMonitor(monitor)
            localKeyMonitor = nil
        }
    }

    private func centerOnActiveScreen() {
        let mouse = NSEvent.mouseLocation
        let screen = NSScreen.screens.first { NSMouseInRect(mouse, $0.frame, false) }
            ?? NSScreen.main
            ?? NSScreen.screens.first
        guard let screen = screen else { return }
        let visible = screen.visibleFrame
        let size = window.frame.size
        let origin = NSPoint(
            x: visible.midX - size.width / 2,
            y: visible.midY - size.height / 2
        )
        window.setFrameOrigin(origin)
    }

    // MARK: - Queries

    func controlTextDidChange(_ obj: Notification) {
        guard !suppressTextChanges else { return }
        closeActionPanel(refocus: false)
        refreshForCurrentQuery(preservingSelection: false)
    }

    func controlTextDidBeginEditing(_ obj: Notification) {
        guard let editor = obj.userInfo?["NSFieldEditor"] as? NSTextView else { return }
        editor.insertionPointColor = PaletteTheme.accent
        editor.selectedTextAttributes = [
            .backgroundColor: PaletteTheme.selectionTextBackground,
            .foregroundColor: PaletteTheme.primaryText,
        ]
    }

    func control(_ control: NSControl, textView: NSTextView, doCommandBy commandSelector: Selector) -> Bool {
        switch NSStringFromSelector(commandSelector) {
        case "moveUp:":
            moveSelection(by: -1)
            return true
        case "moveDown:":
            moveSelection(by: 1)
            return true
        case "movePageUp:", "pageUp:", "scrollPageUp:":
            moveSelection(by: -5)
            return true
        case "movePageDown:", "pageDown:", "scrollPageDown:":
            moveSelection(by: 5)
            return true
        case "insertNewline:":
            activateSelected()
            return true
        case "cancelOperation:":
            hidePalette()
            return true
        default:
            return false
        }
    }

    private func refreshForCurrentQuery(preservingSelection: Bool) {
        cancelFileSearch()
        invalidateAi()
        let query = searchField.stringValue
        let previousSelectionID = preservingSelection ? selectedResult?.id : nil
        do {
            let response = try core.search(
                query: query,
                files: [],
                filesReady: false,
                useIndexedFiles: false,
                maxResults: PaletteTheme.rowCount,
                date: KeyrivenCore.localDateString()
            )
            render(response: response, preserveSelectionID: previousSelectionID)
            scheduleFileSearch(for: response, query: query)
        } catch {
            renderFailure("The shared Keyriven core is unavailable.")
        }
    }

    private func render(response: CoreSearchResponse, preserveSelectionID: String?) {
        closeActionPanel(refocus: false)
        guard !response.isError else {
            renderFailure(response.error ?? "Search failed.")
            return
        }
        results = Array(response.results.prefix(PaletteTheme.rowCount))
        let actionableIndices = results.indices.filter { results[$0].actionable }
        if let previousID = preserveSelectionID,
           let preserved = actionableIndices.first(where: { results[$0].id == previousID })
        {
            selectedIndex = preserved
        } else {
            selectedIndex = actionableIndices.first ?? 0
        }
        applyRows()
        updateFooter()
    }

    private func renderFailure(_ message: String) {
        results = [
            CoreResult(
                id: "hint:core-error",
                kind: "hint",
                title: "Keyriven core error",
                subtitle: message,
                action: "none",
                value: "",
                iconRef: "",
                score: 0,
                actionable: false
            ),
        ]
        selectedIndex = 0
        applyRows()
        updateFooter()
    }

    private func applyRows() {
        for index in 0..<rowViews.count {
            let result: CoreResult? = index < results.count ? results[index] : nil
            let icon = result.flatMap { IconProvider.shared.icon(for: $0) }
            let selected = index == selectedIndex && (result?.actionable ?? false)
            rowViews[index].configure(with: result, icon: icon, selected: selected)
        }
    }

    // MARK: - Spotlight / native file candidates

    private func cancelFileSearch() {
        fileGeneration += 1
        fileDebounce?.cancel()
        fileDebounce = nil
        fileSearch.cancel()
    }

    private func scheduleFileSearch(for response: CoreSearchResponse, query: String) {
        guard !response.isError, let fileQuery = response.fileQuery, !fileQuery.isEmpty else {
            return
        }
        let generation = fileGeneration
        // Single-character queries are too broad for Spotlight; let the core
        // finish immediately with no file candidates instead of spinning.
        if fileQuery.count < 2 {
            finishFileSearch(generation: generation, query: query, paths: [])
            return
        }
        let work = DispatchWorkItem { [weak self] in
            guard let self = self,
                  generation == self.fileGeneration,
                  self.window.isVisible,
                  self.searchField.stringValue == query
            else {
                return
            }
            self.fileSearch.search(fileQuery) { [weak self] paths in
                guard let self = self else { return }
                if Thread.isMainThread {
                    self.finishFileSearch(generation: generation, query: query, paths: paths)
                } else {
                    DispatchQueue.main.async { [weak self] in
                        self?.finishFileSearch(generation: generation, query: query, paths: paths)
                    }
                }
            }
        }
        fileDebounce = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.14, execute: work)
    }

    private func finishFileSearch(generation: Int, query: String, paths: [String]) {
        guard generation == fileGeneration,
              window.isVisible,
              searchField.stringValue == query
        else {
            return
        }
        let files = paths.map { path in
            CoreFile(path: path, subtitle: fileSubtitle(for: path))
        }
        let previousSelectionID = selectedResult?.id
        do {
            let response = try core.search(
                query: query,
                files: files,
                filesReady: true,
                useIndexedFiles: false,
                maxResults: PaletteTheme.rowCount,
                date: KeyrivenCore.localDateString()
            )
            render(response: response, preserveSelectionID: previousSelectionID)
        } catch {
            renderFailure("The shared Keyriven core is unavailable.")
        }
    }

    private func fileSubtitle(for path: String) -> String {
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        let parent = (path as NSString).deletingLastPathComponent
        if parent.isEmpty || parent == "/" { return "File" }
        let displayParent: String
        if parent == home {
            displayParent = "Home"
        } else if parent.hasPrefix(home + "/") {
            displayParent = String(parent.dropFirst(home.count + 1))
        } else {
            displayParent = parent
        }
        let tail = displayParent.split(separator: "/").suffix(2).joined(separator: "/")
        return tail.isEmpty ? "File" : "File · \(tail)"
    }

    // MARK: - BYOK AI (explicit submission only)

    var isAiPendingForTesting: Bool {
        aiTracker.isPending
    }

    private func invalidateAi() {
        aiTracker.invalidate()
        aiTask?.cancel()
        aiTask = nil
        aiState = .idle
    }

    private func submitAi(question: String) {
        guard !question.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            renderAiFailure("Type a question after '?', then press Enter")
            return
        }
        guard !aiTracker.isPending else { return }
        let submittedText = searchField.stringValue
        let query = submittedText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard query.hasPrefix("?") else {
            return
        }
        let config = AiConfigResolver.resolve(
            settings: aiSettings.load(),
            secretStore: aiSecrets,
            environment: aiEnvironment()
        )
        guard config.apiKey != nil else {
            aiState = .failure(0, submittedText, AiConfigResolver.missingKeyMessage)
            renderAiFailure(AiConfigResolver.missingKeyMessage)
            return
        }
        let generation = aiTracker.begin()
        aiState = .pending(generation, submittedText)
        renderAiPending()
        aiTask = aiClient.ask(query: query, config: config) { [weak self] result in
            guard let self = self else { return }
            self.finishAi(generation: generation, query: submittedText, result: result)
        }
    }

    private func finishAi(
        generation: UInt64,
        query: String,
        result: Result<String, KeyrivenAiFailure>
    ) {
        guard aiTracker.complete(generation) else { return }
        guard case .pending(let pendingGeneration, let pendingQuery) = aiState,
              pendingGeneration == generation,
              pendingQuery == query,
              searchField.stringValue == query
        else {
            return
        }
        aiTask = nil
        switch result {
        case .success(let answer):
            aiState = .answer(generation, query, answer)
            renderAiAnswer(answer)
        case .failure(let failure):
            aiState = .failure(generation, query, failure.message)
            renderAiFailure(failure.message)
        }
    }

    private func renderAiPending() {
        renderLocalRows([
            CoreResult(
                id: "ai:pending",
                kind: "hint",
                title: "Asking AI provider…",
                subtitle: "Waiting for your configured provider",
                action: "none",
                value: "",
                iconRef: "",
                score: 0,
                actionable: false
            ),
        ])
    }

    private func renderAiAnswer(_ answer: String) {
        renderLocalRows([
            CoreResult(
                id: "ai:answer",
                kind: "ai",
                title: "AI answer",
                subtitle: Self.displaySnippet(answer),
                action: "copy",
                value: answer,
                iconRef: "symbol:questionmark",
                score: 0,
                actionable: true
            ),
        ])
    }

    private func renderAiFailure(_ message: String) {
        renderLocalRows([
            CoreResult(
                id: "ai:error",
                kind: "hint",
                title: "AI request failed",
                subtitle: message,
                action: "none",
                value: "",
                iconRef: "",
                score: 0,
                actionable: false
            ),
        ])
    }

    private func renderLocalRows(_ rows: [CoreResult]) {
        closeActionPanel(refocus: false)
        results = rows
        let actionableIndices = results.indices.filter { results[$0].actionable }
        selectedIndex = actionableIndices.first ?? 0
        applyRows()
        updateFooter()
    }

    private static func displaySnippet(_ text: String) -> String {
        let collapsed = text
            .split(whereSeparator: { $0.isWhitespace })
            .joined(separator: " ")
        let limit = 280
        if collapsed.count <= limit {
            return collapsed
        }
        return String(collapsed.prefix(limit)) + "…"
    }

    // MARK: - Selection, footer and activation

    private var selectedResult: CoreResult? {
        guard results.indices.contains(selectedIndex) else { return nil }
        return results[selectedIndex]
    }

    private func moveSelection(by delta: Int) {
        closeActionPanel(refocus: false)
        let actionable = results.indices.filter { results[$0].actionable }
        guard !actionable.isEmpty else { return }
        let currentPosition = actionable.firstIndex(of: selectedIndex) ?? 0
        let nextPosition: Int
        if delta == 1 {
            nextPosition = (currentPosition + 1) % actionable.count
        } else if delta == -1 {
            nextPosition = (currentPosition - 1 + actionable.count) % actionable.count
        } else {
            nextPosition = min(max(currentPosition + delta, 0), actionable.count - 1)
        }
        let nextIndex = actionable[nextPosition]
        guard nextIndex != selectedIndex else { return }
        selectedIndex = nextIndex
        applyRows()
        updateFooter()
        announceSelection()
    }

    private func updateFooter() {
        let actionableCount = results.filter { $0.actionable }.count
        let current = selectedResult
        let keyAttributes: [NSAttributedString.Key: Any] = [
            .font: PaletteTheme.monospacedFont(11.5, weight: .semibold),
            .foregroundColor: PaletteTheme.primaryText,
        ]
        let textAttributes: [NSAttributedString.Key: Any] = [
            .font: PaletteTheme.font(11.5, weight: .regular),
            .foregroundColor: PaletteTheme.secondaryText,
        ]
        let hint = NSMutableAttributedString()
        func add(_ key: String, _ label: String) {
            if hint.length > 0 {
                hint.append(NSAttributedString(string: "   ", attributes: textAttributes))
            }
            hint.append(NSAttributedString(string: key, attributes: keyAttributes))
            hint.append(NSAttributedString(string: " " + label, attributes: textAttributes))
        }
        if !actionPanel.isHidden {
            add("↑↓", "Choose")
            add("↵", "Select")
            add("esc", "Close")
            footerHintLabel.attributedStringValue = hint
            return
        }
        if actionableCount > 1 {
            add("↑↓", "Navigate")
        }
        if let current = current, current.actionable {
            if current.isMonitorCommand {
                add("↵", "Open monitor")
            } else {
                switch current.resultAction {
                case .launchApp:
                    add("↵", "Open app")
                case .openFile:
                    add("↵", "Open file")
                case .openUrl:
                    add("↵", "Open link")
                case .openCommand:
                    add("↵", "Open command")
                case .focusWindow:
                    add("↵", "Focus window")
                case .askAi:
                    add("↵", "Ask AI")
                case .copy:
                    add("↵", "Copy result")
                case .none:
                    break
                }
            }
            if !core.contextActions(for: current, favorite: isFavorite(current)).isEmpty {
                add("tab", "Actions")
            }
        }
        add("esc", "Close")
        footerHintLabel.attributedStringValue = hint
    }

    private func announceSelection() {
        guard let current = selectedResult else { return }
        let label = current.subtitle.isEmpty ? current.title : "\(current.title), \(current.subtitle)"
        NSAccessibility.post(
            element: searchField,
            notification: .announcementRequested,
            userInfo: [
                .announcement: label,
                .priority: NSAccessibilityPriorityLevel.medium.rawValue,
            ]
        )
    }

    private func activateSelected() {
        guard let current = selectedResult, current.actionable else { return }
        activate(result: current)
    }

    private func activateFromClick(_ result: CoreResult) {
        closeActionPanel(refocus: false)
        guard let index = results.firstIndex(where: { $0.id == result.id }), results[index].actionable else {
            return
        }
        selectedIndex = index
        applyRows()
        updateFooter()
        activate(result: results[index])
    }

    private func activate(result: CoreResult) {
        if result.isMonitorCommand {
            let opened = onOpenMonitor != nil
            onOpenMonitor?()
            if opened {
                core.recordUse(for: result)
            }
            hidePalette()
            return
        }
        switch result.resultAction {
        case .launchApp, .openFile:
            if openPath(result.value) {
                core.recordUse(for: result)
                hidePalette()
            } else {
                presentOpenFailure(for: result)
            }
        case .openUrl:
            guard let url = URL(string: result.value),
                  let scheme = url.scheme?.lowercased(),
                  scheme == "http" || scheme == "https"
            else {
                presentOpenFailure(for: result)
                return
            }
            if NSWorkspace.shared.open(url) {
                hidePalette()
            } else {
                presentOpenFailure(for: result)
            }
        case .openCommand:
            openCommand(result)
        case .focusWindow:
            if let error = windowManager?.performAction(windowId: result.value, action: "focus_window") {
                presentWindowActionFailure(error)
            } else {
                hidePalette()
            }
        case .askAi:
            submitAi(question: result.value)
        case .copy:
            SystemIntegration.copyToClipboard(result.value)
            hidePalette()
        case .none:
            break
        }
    }

    private func presentOpenFailure(for result: CoreResult) {
        alertActive = true
        defer {
            alertActive = false
            if window.isVisible {
                NSApp.activate(ignoringOtherApps: true)
                window.makeKeyAndOrderFront(nil)
                window.makeFirstResponder(searchField)
            }
        }
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "Could not open \(result.title)"
        alert.informativeText = "The item may have been moved or removed."
        alert.addButton(withTitle: "OK")
        alert.runModal()
    }

    // MARK: - NSWindowDelegate

    func windowDidResignKey(_ notification: Notification) {
        guard !alertActive, window.isVisible else { return }
        hidePalette()
    }
}
