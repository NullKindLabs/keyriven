import AppKit
import KeyrivenMonitorKit

final class MonitorWindow: NSWindow {
    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { true }
}

/// AppKit dashboard for Keyriven Monitor. One window, sidebar of configured
/// hosts, detail pane with metric cards, bounded history graphs, active alert
/// banners, top processes and keyboard/accessibility support. Renders
/// `MonitorEngine` state; all validation, polling and alert evaluation live in
/// the shared core and `KeyrivenMonitorKit`.
final class MonitorWindowController: NSWindowController, NSWindowDelegate {
    var onRefresh: (() -> Void)?
    var onSelectHost: ((String) -> Void)?

    private let background = PaletteBackgroundView(frame: .zero)
    private let sidebarSummaryLabel = NSTextField(labelWithString: "")
    private let sidebarScroll = NSScrollView()
    private let sidebarStack = NSStackView()
    private let hostNameLabel = NSTextField(labelWithString: "Keyriven Monitor")
    private let statusPill = MonitorStatusPillView()
    private let lastUpdatedLabel = NSTextField(labelWithString: "")
    private let refreshButton = NSButton(title: "Refresh", target: nil, action: nil)
    private let footerLabel = NSTextField(labelWithString: "")
    private let contentScroll = NSScrollView()
    private let contentStack = NSStackView()
    private let alertStack = NSStackView()
    private let processStack = NSStackView()
    private let processEmptyLabel = NSTextField(labelWithString: "No process data available.")
    private let graphCPU = MetricGraphView()
    private let graphMemory = MetricGraphView()
    private let graphTemperature = MetricGraphView()
    private let graphNetwork = MetricGraphView()
    private let emptyStateView = NSView()
    private let emptyTitleLabel = NSTextField(labelWithString: "")
    private let emptyBodyLabel = NSTextField(wrappingLabelWithString: "")
    private let emptyPathLabel = NSTextField(wrappingLabelWithString: "")
    private let emptyReloadButton = NSButton(title: "Reload Configuration", target: nil, action: nil)

    private let cards: [MonitorCardView] = (0..<8).map { _ in MonitorCardView(frame: .zero) }
    private var hostRows: [MonitorHostRowView] = []
    private var hostRowIds: [String] = []
    private var hostRowNames: [String] = []
    private var states: [MonitorHostState] = []
    private var selectedHostId: String?
    private var configPath: String = ""
    private var keyMonitor: Any?

    init() {
        let window = MonitorWindow(
            contentRect: NSRect(x: 0, y: 0, width: 960, height: 660),
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        window.title = "Keyriven Monitor"
        window.titleVisibility = .hidden
        window.titlebarAppearsTransparent = true
        window.isMovableByWindowBackground = true
        window.isOpaque = false
        window.backgroundColor = .clear
        window.hasShadow = true
        window.isReleasedWhenClosed = false
        window.minSize = NSSize(width: 860, height: 560)
        window.collectionBehavior = [.fullScreenAuxiliary]
        super.init(window: window)
        window.delegate = self

        background.frame = NSRect(x: 0, y: 0, width: 960, height: 660)
        background.autoresizingMask = [.width, .height]
        window.contentView = background
        buildInterface()
        installKeyMonitor()
        showEmptyState(
            title: "Remote monitoring is off",
            body: "Keyriven Monitor is optional and off by default. Add your SSH host aliases and alert thresholds to the configuration file, then reload.",
            path: "",
            showReload: false
        )
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    deinit {
        if let monitor = keyMonitor {
            NSEvent.removeMonitor(monitor)
        }
    }

    // MARK: - Construction

    private func buildInterface() {
        let sidebar = NSView()
        sidebar.translatesAutoresizingMaskIntoConstraints = false
        background.addSubview(sidebar)

        let divider = HairlineView(color: PaletteTheme.divider)
        background.addSubview(divider)

        let main = NSView()
        main.translatesAutoresizingMaskIntoConstraints = false
        background.addSubview(main)

        NSLayoutConstraint.activate([
            sidebar.leadingAnchor.constraint(equalTo: background.leadingAnchor),
            sidebar.topAnchor.constraint(equalTo: background.topAnchor),
            sidebar.bottomAnchor.constraint(equalTo: background.bottomAnchor),
            sidebar.widthAnchor.constraint(equalToConstant: 220),

            divider.leadingAnchor.constraint(equalTo: sidebar.trailingAnchor),
            divider.topAnchor.constraint(equalTo: background.topAnchor),
            divider.bottomAnchor.constraint(equalTo: background.bottomAnchor),
            divider.widthAnchor.constraint(equalToConstant: 1),

            main.leadingAnchor.constraint(equalTo: divider.trailingAnchor),
            main.trailingAnchor.constraint(equalTo: background.trailingAnchor),
            main.topAnchor.constraint(equalTo: background.topAnchor),
            main.bottomAnchor.constraint(equalTo: background.bottomAnchor),
        ])

        // Sidebar: heading, summary, host list.
        let heading = NSTextField(labelWithString: "MONITOR")
        heading.font = PaletteTheme.font(10.5, weight: .semibold)
        heading.textColor = PaletteTheme.secondaryText
        heading.translatesAutoresizingMaskIntoConstraints = false
        sidebar.addSubview(heading)

        sidebarSummaryLabel.font = PaletteTheme.font(11, weight: .regular)
        sidebarSummaryLabel.textColor = PaletteTheme.secondaryText
        sidebarSummaryLabel.lineBreakMode = .byTruncatingTail
        sidebarSummaryLabel.maximumNumberOfLines = 1
        sidebarSummaryLabel.translatesAutoresizingMaskIntoConstraints = false
        sidebar.addSubview(sidebarSummaryLabel)

        sidebarScroll.translatesAutoresizingMaskIntoConstraints = false
        sidebarScroll.drawsBackground = false
        sidebarScroll.hasVerticalScroller = true
        sidebarScroll.autohidesScrollers = true
        sidebarScroll.borderType = .noBorder
        sidebarScroll.automaticallyAdjustsContentInsets = false
        sidebar.addSubview(sidebarScroll)

        let sidebarDocument = FlippedView()
        sidebarDocument.translatesAutoresizingMaskIntoConstraints = false
        sidebarScroll.documentView = sidebarDocument
        sidebarStack.orientation = .vertical
        sidebarStack.alignment = .leading
        sidebarStack.spacing = 2
        sidebarStack.translatesAutoresizingMaskIntoConstraints = false
        sidebarDocument.addSubview(sidebarStack)
        NSLayoutConstraint.activate([
            heading.leadingAnchor.constraint(equalTo: sidebar.leadingAnchor, constant: 18),
            heading.topAnchor.constraint(equalTo: sidebar.topAnchor, constant: 34),
            sidebarSummaryLabel.leadingAnchor.constraint(equalTo: heading.leadingAnchor),
            sidebarSummaryLabel.trailingAnchor.constraint(lessThanOrEqualTo: sidebar.trailingAnchor, constant: -12),
            sidebarSummaryLabel.topAnchor.constraint(equalTo: heading.bottomAnchor, constant: 3),

            sidebarScroll.leadingAnchor.constraint(equalTo: sidebar.leadingAnchor),
            sidebarScroll.trailingAnchor.constraint(equalTo: sidebar.trailingAnchor),
            sidebarScroll.topAnchor.constraint(equalTo: sidebarSummaryLabel.bottomAnchor, constant: 10),
            sidebarScroll.bottomAnchor.constraint(equalTo: sidebar.bottomAnchor, constant: -10),

            sidebarDocument.leadingAnchor.constraint(equalTo: sidebarScroll.contentView.leadingAnchor),
            sidebarDocument.topAnchor.constraint(equalTo: sidebarScroll.contentView.topAnchor),
            sidebarDocument.widthAnchor.constraint(equalTo: sidebarScroll.contentView.widthAnchor),
            sidebarStack.leadingAnchor.constraint(equalTo: sidebarDocument.leadingAnchor, constant: 8),
            sidebarStack.trailingAnchor.constraint(equalTo: sidebarDocument.trailingAnchor, constant: -8),
            sidebarStack.topAnchor.constraint(equalTo: sidebarDocument.topAnchor, constant: 2),
            sidebarStack.bottomAnchor.constraint(equalTo: sidebarDocument.bottomAnchor, constant: -8),
        ])

        // Main header: host name, status pill, last update, refresh button.
        hostNameLabel.font = PaletteTheme.font(21, weight: .semibold)
        hostNameLabel.textColor = PaletteTheme.primaryText
        hostNameLabel.lineBreakMode = .byTruncatingTail
        hostNameLabel.maximumNumberOfLines = 1
        hostNameLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        hostNameLabel.translatesAutoresizingMaskIntoConstraints = false
        main.addSubview(hostNameLabel)

        main.addSubview(statusPill)

        lastUpdatedLabel.font = PaletteTheme.font(11.5, weight: .regular)
        lastUpdatedLabel.textColor = PaletteTheme.secondaryText
        lastUpdatedLabel.lineBreakMode = .byTruncatingTail
        lastUpdatedLabel.maximumNumberOfLines = 1
        lastUpdatedLabel.translatesAutoresizingMaskIntoConstraints = false
        main.addSubview(lastUpdatedLabel)

        refreshButton.bezelStyle = .rounded
        refreshButton.controlSize = .small
        refreshButton.font = PaletteTheme.font(12, weight: .medium)
        refreshButton.target = self
        refreshButton.action = #selector(refreshClicked(_:))
        refreshButton.toolTip = "Refresh now (⌘R)"
        refreshButton.setAccessibilityLabel("Refresh host metrics")
        refreshButton.translatesAutoresizingMaskIntoConstraints = false
        main.addSubview(refreshButton)

        let footerDivider = HairlineView(color: PaletteTheme.divider)
        main.addSubview(footerDivider)

        footerLabel.font = PaletteTheme.font(11.5, weight: .regular)
        footerLabel.textColor = PaletteTheme.secondaryText
        footerLabel.lineBreakMode = .byTruncatingTail
        footerLabel.maximumNumberOfLines = 1
        footerLabel.translatesAutoresizingMaskIntoConstraints = false
        footerLabel.attributedStringValue = footerHints()
        main.addSubview(footerLabel)

        // Main scrollable dashboard content.
        contentScroll.translatesAutoresizingMaskIntoConstraints = false
        contentScroll.drawsBackground = false
        contentScroll.hasVerticalScroller = true
        contentScroll.autohidesScrollers = true
        contentScroll.borderType = .noBorder
        contentScroll.automaticallyAdjustsContentInsets = false
        main.addSubview(contentScroll)

        let contentDocument = FlippedView()
        contentDocument.translatesAutoresizingMaskIntoConstraints = false
        contentScroll.documentView = contentDocument
        contentStack.orientation = .vertical
        contentStack.alignment = .leading
        contentStack.spacing = 12
        contentStack.translatesAutoresizingMaskIntoConstraints = false
        contentDocument.addSubview(contentStack)
        NSLayoutConstraint.activate([
            hostNameLabel.leadingAnchor.constraint(equalTo: main.leadingAnchor, constant: 22),
            hostNameLabel.topAnchor.constraint(equalTo: main.topAnchor, constant: 34),
            hostNameLabel.trailingAnchor.constraint(lessThanOrEqualTo: statusPill.leadingAnchor, constant: -10),

            statusPill.leadingAnchor.constraint(equalTo: hostNameLabel.trailingAnchor, constant: 10),
            statusPill.centerYAnchor.constraint(equalTo: hostNameLabel.centerYAnchor),
            statusPill.trailingAnchor.constraint(lessThanOrEqualTo: refreshButton.leadingAnchor, constant: -12),

            refreshButton.trailingAnchor.constraint(equalTo: main.trailingAnchor, constant: -20),
            refreshButton.centerYAnchor.constraint(equalTo: hostNameLabel.centerYAnchor),

            lastUpdatedLabel.leadingAnchor.constraint(equalTo: hostNameLabel.leadingAnchor),
            lastUpdatedLabel.trailingAnchor.constraint(lessThanOrEqualTo: main.trailingAnchor, constant: -20),
            lastUpdatedLabel.topAnchor.constraint(equalTo: hostNameLabel.bottomAnchor, constant: 3),

            contentScroll.leadingAnchor.constraint(equalTo: main.leadingAnchor),
            contentScroll.trailingAnchor.constraint(equalTo: main.trailingAnchor),
            contentScroll.topAnchor.constraint(equalTo: lastUpdatedLabel.bottomAnchor, constant: 12),
            contentScroll.bottomAnchor.constraint(equalTo: footerDivider.topAnchor),

            footerDivider.leadingAnchor.constraint(equalTo: main.leadingAnchor),
            footerDivider.trailingAnchor.constraint(equalTo: main.trailingAnchor),
            footerDivider.bottomAnchor.constraint(equalTo: footerLabel.topAnchor, constant: -9),
            footerDivider.heightAnchor.constraint(equalToConstant: 1),

            footerLabel.leadingAnchor.constraint(equalTo: main.leadingAnchor, constant: 22),
            footerLabel.trailingAnchor.constraint(lessThanOrEqualTo: main.trailingAnchor, constant: -20),
            footerLabel.bottomAnchor.constraint(equalTo: main.bottomAnchor, constant: -11),
            footerLabel.heightAnchor.constraint(equalToConstant: 16),

            contentDocument.leadingAnchor.constraint(equalTo: contentScroll.contentView.leadingAnchor),
            contentDocument.topAnchor.constraint(equalTo: contentScroll.contentView.topAnchor),
            contentDocument.widthAnchor.constraint(equalTo: contentScroll.contentView.widthAnchor),
            contentStack.leadingAnchor.constraint(equalTo: contentDocument.leadingAnchor, constant: 22),
            contentStack.trailingAnchor.constraint(equalTo: contentDocument.trailingAnchor, constant: -22),
            contentStack.topAnchor.constraint(equalTo: contentDocument.topAnchor, constant: 2),
            contentStack.bottomAnchor.constraint(equalTo: contentDocument.bottomAnchor, constant: -20),
        ])

        buildContent()
        buildEmptyState(in: main)
    }

    private func buildContent() {
        // Alert banners.
        alertStack.orientation = .vertical
        alertStack.alignment = .leading
        alertStack.spacing = 8
        alertStack.translatesAutoresizingMaskIntoConstraints = false
        alertStack.isHidden = true
        contentStack.addArrangedSubview(alertStack)
        alertStack.widthAnchor.constraint(equalTo: contentStack.widthAnchor).isActive = true

        // Metric cards: 2 rows x 4 cards.
        let row1 = NSStackView(views: cards[0..<4].map { $0 as NSView })
        let row2 = NSStackView(views: cards[4..<8].map { $0 as NSView })
        for row in [row1, row2] {
            row.orientation = .horizontal
            row.distribution = .fillEqually
            row.alignment = .top
            row.spacing = 10
            row.translatesAutoresizingMaskIntoConstraints = false
            contentStack.addArrangedSubview(row)
            row.widthAnchor.constraint(equalTo: contentStack.widthAnchor).isActive = true
        }
        for index in 1..<4 {
            cards[index].heightAnchor.constraint(equalTo: cards[0].heightAnchor).isActive = true
            cards[index + 4].heightAnchor.constraint(equalTo: cards[4].heightAnchor).isActive = true
        }

        // History graphs: 2 rows x 2 graphs.
        let graphRow1 = NSStackView(views: [graphCPU, graphMemory])
        let graphRow2 = NSStackView(views: [graphTemperature, graphNetwork])
        for row in [graphRow1, graphRow2] {
            row.orientation = .horizontal
            row.distribution = .fillEqually
            row.alignment = .top
            row.spacing = 10
            row.translatesAutoresizingMaskIntoConstraints = false
            contentStack.addArrangedSubview(row)
            row.widthAnchor.constraint(equalTo: contentStack.widthAnchor).isActive = true
        }

        // Top processes.
        let processTitle = NSTextField(labelWithString: "TOP PROCESSES")
        processTitle.font = PaletteTheme.font(10.5, weight: .semibold)
        processTitle.textColor = PaletteTheme.secondaryText
        contentStack.addArrangedSubview(processTitle)

        processStack.orientation = .vertical
        processStack.alignment = .leading
        processStack.spacing = 0
        processStack.translatesAutoresizingMaskIntoConstraints = false
        contentStack.addArrangedSubview(processStack)
        processStack.widthAnchor.constraint(equalTo: contentStack.widthAnchor).isActive = true

        processEmptyLabel.font = PaletteTheme.font(12, weight: .regular)
        processEmptyLabel.textColor = PaletteTheme.secondaryText
        contentStack.addArrangedSubview(processEmptyLabel)
    }

    private func buildEmptyState(in main: NSView) {
        emptyStateView.translatesAutoresizingMaskIntoConstraints = false
        main.addSubview(emptyStateView)
        NSLayoutConstraint.activate([
            emptyStateView.leadingAnchor.constraint(equalTo: main.leadingAnchor, constant: 22),
            emptyStateView.trailingAnchor.constraint(equalTo: main.trailingAnchor, constant: -22),
            emptyStateView.topAnchor.constraint(equalTo: main.topAnchor, constant: 86),
            emptyStateView.bottomAnchor.constraint(equalTo: main.bottomAnchor, constant: -44),
        ])

        emptyTitleLabel.font = PaletteTheme.font(17, weight: .semibold)
        emptyTitleLabel.textColor = PaletteTheme.primaryText
        emptyTitleLabel.maximumNumberOfLines = 2
        emptyTitleLabel.translatesAutoresizingMaskIntoConstraints = false

        emptyBodyLabel.font = PaletteTheme.font(12.5, weight: .regular)
        emptyBodyLabel.textColor = PaletteTheme.secondaryText
        emptyBodyLabel.translatesAutoresizingMaskIntoConstraints = false

        emptyPathLabel.font = PaletteTheme.monospacedFont(11, weight: .regular)
        emptyPathLabel.textColor = PaletteTheme.accentText
        emptyPathLabel.isSelectable = true
        emptyPathLabel.translatesAutoresizingMaskIntoConstraints = false

        emptyReloadButton.bezelStyle = .rounded
        emptyReloadButton.target = self
        emptyReloadButton.action = #selector(refreshClicked(_:))
        emptyReloadButton.setAccessibilityLabel("Reload monitor configuration")
        emptyReloadButton.translatesAutoresizingMaskIntoConstraints = false

        let privacyLabel = NSTextField(
            wrappingLabelWithString: "Metrics are collected with your existing SSH client and stay in memory on this Mac. No telemetry, no extra server and no password storage: authentication stays with your SSH agent and host keys."
        )
        privacyLabel.font = PaletteTheme.font(11.5, weight: .regular)
        privacyLabel.textColor = PaletteTheme.placeholderText
        privacyLabel.translatesAutoresizingMaskIntoConstraints = false

        let stack = NSStackView(views: [emptyTitleLabel, emptyBodyLabel, emptyPathLabel, emptyReloadButton, privacyLabel])
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 10
        stack.setCustomSpacing(14, after: emptyPathLabel)
        stack.setCustomSpacing(18, after: emptyReloadButton)
        stack.translatesAutoresizingMaskIntoConstraints = false
        emptyStateView.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: emptyStateView.leadingAnchor, constant: 4),
            stack.trailingAnchor.constraint(equalTo: emptyStateView.trailingAnchor, constant: -4),
            stack.topAnchor.constraint(equalTo: emptyStateView.topAnchor, constant: 4),
            emptyBodyLabel.widthAnchor.constraint(equalTo: stack.widthAnchor),
            emptyPathLabel.widthAnchor.constraint(equalTo: stack.widthAnchor),
            privacyLabel.widthAnchor.constraint(equalTo: stack.widthAnchor),
        ])
    }

    private func footerHints() -> NSAttributedString {
        let keyAttributes: [NSAttributedString.Key: Any] = [
            .font: PaletteTheme.monospacedFont(11, weight: .semibold),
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
        add("↑↓", "Select host")
        add("1–9", "Jump to host")
        add("⌘R", "Refresh")
        add("esc", "Close")
        return hint
    }

    // MARK: - Presentation

    func showDashboard() {
        guard let window = window else { return }
        if let screen = NSScreen.main ?? NSScreen.screens.first {
            let visible = screen.visibleFrame
            if !window.isVisible {
                let size = window.frame.size
                window.setFrameOrigin(
                    NSPoint(
                        x: visible.midX - size.width / 2,
                        y: visible.midY - size.height / 2
                    )
                )
            }
        }
        NSApp.activate(ignoringOtherApps: true)
        window.makeKeyAndOrderFront(nil)
        window.makeFirstResponder(window.contentView)
    }

    func hideDashboard() {
        window?.orderOut(nil)
    }

    var isVisible: Bool {
        window?.isVisible ?? false
    }

    /// Apply a full snapshot of engine state. Called on the main thread.
    func apply(
        config: MonitorConfig,
        configError: String?,
        states newStates: [MonitorHostState],
        selectedHostId requestedHostId: String?,
        configPath path: String
    ) {
        configPath = path
        states = newStates
        self.selectedHostId = requestedHostId ?? newStates.first?.config.id
        let active = config.enabled && configError == nil

        if !active {
            clearHostRows()
            sidebarSummaryLabel.stringValue = configError == nil ? "Off" : "Configuration error"
            hostNameLabel.stringValue = configError == nil ? "Remote monitoring is off" : "Monitor configuration error"
            statusPill.isHidden = true
            lastUpdatedLabel.stringValue = path
            lastUpdatedLabel.toolTip = path
            contentScroll.isHidden = true
            emptyStateView.isHidden = false
            refreshButton.title = "Reload"
            if let configError = configError {
                showEmptyState(
                    title: "Monitor configuration error",
                    body: "Fix the highlighted configuration problem, then reload. Nothing is polled until the configuration is valid.\n\n\(configError)",
                    path: path,
                    showReload: true
                )
            } else {
                showEmptyState(
                    title: "Remote monitoring is off",
                    body: "Keyriven Monitor is optional and off by default. Add your SSH host aliases and alert thresholds to the configuration file, then reload.\n\nSample configuration and setup steps are in docs/monitor.md.",
                    path: path,
                    showReload: true
                )
            }
            return
        }

        refreshButton.title = "Refresh"
        contentScroll.isHidden = false
        emptyStateView.isHidden = true
        statusPill.isHidden = false

        if newStates.isEmpty {
            clearHostRows()
            sidebarSummaryLabel.stringValue = "No hosts"
            hostNameLabel.stringValue = "No hosts configured"
            statusPill.isHidden = true
            lastUpdatedLabel.stringValue = path
            lastUpdatedLabel.toolTip = nil
            contentScroll.isHidden = true
            emptyStateView.isHidden = false
            showEmptyState(
                title: "No hosts configured",
                body: "Monitoring is enabled but no hosts are listed. Add at least one host using an SSH config alias, LAN address or Tailscale name, then reload.",
                path: path,
                showReload: true
            )
            return
        }

        syncHostRows(with: newStates)
        let selected = newStates.first { $0.config.id == self.selectedHostId } ?? newStates[0]
        self.selectedHostId = selected.config.id
        sidebarSummaryLabel.stringValue = sidebarSummary(states: newStates)
        hostNameLabel.stringValue = selected.config.name
        updateHeader(for: selected)
        updateCards(snapshot: selected.snapshot, state: selected)
        updateGraphs(history: selected.history, snapshot: selected.snapshot)
        updateAlerts(selected.activeAlerts)
        updateProcesses(selected.snapshot?.processes ?? [])
        updateSidebarRows()
    }

    private func sidebarSummary(states: [MonitorHostState]) -> String {
        let total = states.count
        let online = states.filter { $0.connectivity == .online }.count
        let alerts = states.reduce(0) { $0 + $1.activeAlerts.count }
        var parts = ["\(online)/\(total) online"]
        if alerts > 0 {
            parts.append("\(alerts) alert\(alerts == 1 ? "" : "s")")
        }
        return parts.joined(separator: " · ")
    }

    private func showEmptyState(title: String, body: String, path: String, showReload: Bool) {
        emptyTitleLabel.stringValue = title
        emptyBodyLabel.stringValue = body
        emptyPathLabel.stringValue = path
        emptyPathLabel.isHidden = path.isEmpty
        emptyReloadButton.isHidden = !showReload
        sidebarSummaryLabel.stringValue = title
    }

    private func syncHostRows(with states: [MonitorHostState]) {
        let ids = states.map { $0.config.id }
        let names = states.map { $0.config.name }
        guard ids != hostRowIds || names != hostRowNames else { return }
        clearHostRows()
        hostRowIds = ids
        hostRowNames = names
        for state in states {
            let row = MonitorHostRowView(frame: .zero)
            let hostId = state.config.id
            row.onSelect = { [weak self] in
                self?.onSelectHost?(hostId)
            }
            sidebarStack.addArrangedSubview(row)
            row.widthAnchor.constraint(equalTo: sidebarStack.widthAnchor).isActive = true
            hostRows.append(row)
        }
    }

    private func clearHostRows() {
        for view in sidebarStack.arrangedSubviews {
            sidebarStack.removeArrangedSubview(view)
            view.removeFromSuperview()
        }
        hostRows = []
        hostRowIds = []
        hostRowNames = []
    }

    private func updateSidebarRows() {
        for (index, state) in states.enumerated() where index < hostRows.count {
            hostRows[index].configure(state: state, selected: state.config.id == selectedHostId)
        }
    }

    private func updateHeader(for state: MonitorHostState) {
        let text: String
        let color: NSColor
        switch state.connectivity {
        case .online:
            text = "ONLINE"
            color = PaletteTheme.success
        case .offline:
            text = "OFFLINE"
            color = PaletteTheme.danger
        case .unknown:
            if state.isPolling {
                text = "CHECKING"
                color = PaletteTheme.accentText
            } else {
                text = "NOT CHECKED"
                color = PaletteTheme.secondaryText
            }
        }
        statusPill.configure(text: text, color: color)

        let now = Date()
        if state.connectivity == .offline {
            if let lastSuccess = state.lastSuccessAt {
                lastUpdatedLabel.stringValue = "Offline · last updated \(MonitorFormat.relativeTime(since: lastSuccess, now: now))"
            } else {
                lastUpdatedLabel.stringValue = "Offline · never reached"
            }
            lastUpdatedLabel.toolTip = state.lastError
        } else if let snapshot = state.snapshot, let lastSuccess = state.lastSuccessAt {
            let hostname = snapshot.host.hostname.isEmpty ? state.config.name : snapshot.host.hostname
            lastUpdatedLabel.stringValue = "\(hostname) · updated \(MonitorFormat.relativeTime(since: lastSuccess, now: now)) via ssh \(state.config.sshAlias)"
            lastUpdatedLabel.toolTip = "SSH alias: \(state.config.sshAlias)"
        } else if state.isPolling {
            lastUpdatedLabel.stringValue = "Checking \(state.config.sshAlias) over SSH…"
            lastUpdatedLabel.toolTip = nil
        } else {
            lastUpdatedLabel.stringValue = "Waiting to poll \(state.config.sshAlias)"
            lastUpdatedLabel.toolTip = nil
        }
    }

    private func updateCards(snapshot: HostSnapshot?, state: MonitorHostState) {
        guard let snapshot = snapshot else {
            let waiting = state.isPolling ? "Checking…" : "No data yet"
            for card in cards {
                card.configure(title: cardTitle(card), value: "—", detail: waiting, secondary: "")
            }
            if state.connectivity == .offline, let error = state.lastError {
                cards[0].configure(title: "CPU", value: "—", detail: "Offline", secondary: error)
            }
            return
        }

        let cpu = snapshot.cpu
        cards[0].configure(
            title: "CPU",
            value: MonitorFormat.percent(cpu.usagePercent, fractionDigits: 1),
            detail: "Load \(String(format: "%.2f", cpu.load1)) · \(cpu.cores) cores",
            secondary: "1m \(String(format: "%.2f", cpu.load1)) · 5m \(String(format: "%.2f", cpu.load5)) · 15m \(String(format: "%.2f", cpu.load15))"
        )

        if let memory = snapshot.memory {
            cards[1].configure(
                title: "Memory",
                value: MonitorFormat.percent(memory.usedPercent),
                detail: "\(MonitorFormat.bytes(memory.usedBytes)) of \(MonitorFormat.bytes(memory.totalBytes))",
                secondary: "\(MonitorFormat.bytes(memory.availableBytes)) available"
            )
        } else {
            cards[1].configure(title: "Memory", value: "Unavailable", detail: "Memory sensor unavailable", secondary: "")
        }

        if let swap = snapshot.swap {
            cards[2].configure(
                title: "Swap",
                value: MonitorFormat.percent(swap.usedPercent),
                detail: swap.totalBytes == 0
                    ? "No swap configured"
                    : "\(MonitorFormat.bytes(swap.usedBytes)) of \(MonitorFormat.bytes(swap.totalBytes))",
                secondary: swap.totalBytes == 0 ? "" : "\(MonitorFormat.bytes(swap.freeBytes)) free"
            )
        } else {
            cards[2].configure(title: "Swap", value: "Unavailable", detail: "Swap sensor unavailable", secondary: "")
        }

        if let temperature = cpu.temperatureC {
            cards[3].configure(
                title: "Temperature",
                value: MonitorFormat.temperature(temperature),
                detail: "CPU package sensor",
                secondary: ""
            )
        } else {
            cards[3].configure(
                title: "Temperature",
                value: "Unavailable",
                detail: "No CPU temperature sensor",
                secondary: "Sensor missing on this host"
            )
        }

        if let disk = snapshot.disk {
            cards[4].configure(
                title: "Disk \(disk.mount)",
                value: MonitorFormat.percent(disk.usedPercent),
                detail: "\(MonitorFormat.bytes(disk.usedBytes)) of \(MonitorFormat.bytes(disk.totalBytes))",
                secondary: "\(MonitorFormat.bytes(disk.freeBytes)) free"
            )
        } else {
            cards[4].configure(title: "Disk", value: "Unavailable", detail: "Disk usage unavailable", secondary: "")
        }

        if let battery = snapshot.battery {
            let stateText: String
            if battery.charging {
                stateText = "Charging"
            } else if battery.status.lowercased() == "full" {
                stateText = "Full"
            } else {
                stateText = battery.status
            }
            cards[5].configure(
                title: "Battery",
                value: MonitorFormat.batteryCharge(battery),
                detail: stateText,
                secondary: "Health \(MonitorFormat.batteryHealth(battery)) · \(MonitorFormat.cycles(battery)) cycles · \(MonitorFormat.batteryEnergy(battery))"
            )
        } else {
            cards[5].configure(title: "Battery", value: "Not present", detail: "No battery detected", secondary: "")
        }

        if let network = snapshot.network {
            let interfaces = network.interfaces.isEmpty ? "No non-loopback interfaces" : network.interfaces.joined(separator: ", ")
            cards[6].configure(
                title: "Network",
                value: "↓ \(MonitorFormat.rate(network.rxBytesPerSec))",
                detail: "↑ \(MonitorFormat.rate(network.txBytesPerSec))",
                secondary: interfaces
            )
        } else {
            cards[6].configure(title: "Network", value: "Unavailable", detail: "Network counters unavailable", secondary: "")
        }

        cards[7].configure(
            title: "Uptime",
            value: MonitorFormat.uptime(snapshot.host.uptimeSeconds),
            detail: snapshot.host.os.isEmpty ? "Linux" : snapshot.host.os,
            secondary: "\(snapshot.host.hostname) · kernel \(snapshot.host.kernel)"
        )
    }

    private func cardTitle(_ card: MonitorCardView) -> String {
        guard let index = cards.firstIndex(where: { $0 === card }) else { return "" }
        return ["CPU", "Memory", "Swap", "Temperature", "Disk", "Battery", "Network", "Uptime"][index]
    }

    private func updateGraphs(history: MetricHistory, snapshot: HostSnapshot?) {
        graphCPU.configure(
            title: "CPU history",
            currentText: snapshot.map { MonitorFormat.percent($0.cpu.usagePercent, fractionDigits: 1) } ?? "—",
            series: [MonitorGraphSeries(values: history.cpuSeries, color: PaletteTheme.accent)],
            rangeText: MonitorFormat.graphRange(history.cpuSeries, unit: "%"),
            fixedMax: 100
        )
        graphMemory.configure(
            title: "Memory history",
            currentText: snapshot?.memory.map { MonitorFormat.percent($0.usedPercent) } ?? "Unavailable",
            series: [MonitorGraphSeries(values: history.memorySeries, color: PaletteTheme.accent)],
            rangeText: MonitorFormat.graphRange(history.memorySeries, unit: "%"),
            fixedMax: 100
        )
        let temperatureText: String
        if let temperature = snapshot?.cpu.temperatureC {
            temperatureText = MonitorFormat.temperature(temperature)
        } else {
            temperatureText = "Unavailable"
        }
        graphTemperature.configure(
            title: "Temperature history",
            currentText: temperatureText,
            series: [MonitorGraphSeries(values: history.temperatureSeries, color: PaletteTheme.accent)],
            rangeText: MonitorFormat.graphRange(history.temperatureSeries, unit: "°C"),
            fixedMax: 100
        )
        let rxSeries = history.rxSeries
        let txSeries = history.txSeries
        let rxValues = rxSeries.compactMap { $0 }
        let txValues = txSeries.compactMap { $0 }
        let rangeText: String
        if rxValues.isEmpty && txValues.isEmpty {
            rangeText = "No samples yet"
        } else {
            rangeText = "rx max \(MonitorFormat.rate(rxValues.max())) · tx max \(MonitorFormat.rate(txValues.max()))"
        }
        graphNetwork.configure(
            title: "Network history",
            currentText: snapshot?.network.map {
                "↓ \(MonitorFormat.rate($0.rxBytesPerSec)) ↑ \(MonitorFormat.rate($0.txBytesPerSec))"
            } ?? "Unavailable",
            series: [
                MonitorGraphSeries(values: rxSeries, color: PaletteTheme.accent),
                MonitorGraphSeries(values: txSeries, color: PaletteTheme.secondaryText),
            ],
            rangeText: rangeText,
            fixedMax: nil
        )
    }

    private func updateAlerts(_ alerts: [MonitorAlert]) {
        for view in alertStack.arrangedSubviews {
            alertStack.removeArrangedSubview(view)
            view.removeFromSuperview()
        }
        for alert in alerts {
            let banner = MonitorAlertBannerView(alert: alert)
            alertStack.addArrangedSubview(banner)
            banner.widthAnchor.constraint(equalTo: alertStack.widthAnchor).isActive = true
        }
        alertStack.isHidden = alerts.isEmpty
    }

    private func updateProcesses(_ processes: [ProcessMetrics]) {
        for view in processStack.arrangedSubviews {
            processStack.removeArrangedSubview(view)
            view.removeFromSuperview()
        }
        let limited = Array(processes.prefix(10))
        for process in limited {
            let row = MonitorProcessRowView(process: process)
            processStack.addArrangedSubview(row)
            row.widthAnchor.constraint(equalTo: processStack.widthAnchor).isActive = true
        }
        processStack.isHidden = limited.isEmpty
        processEmptyLabel.isHidden = !limited.isEmpty
    }

    // MARK: - Keyboard and actions

    private func installKeyMonitor() {
        keyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self = self, let window = self.window, window.isVisible else { return event }
            guard event.window === window || NSApp.keyWindow === window else { return event }
            let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
            let characters = event.charactersIgnoringModifiers?.lowercased() ?? ""
            if flags.contains(.command), characters == "r" {
                self.onRefresh?()
                return nil
            }
            if flags.contains(.command), characters == "w" {
                self.hideDashboard()
                return nil
            }
            if flags == .control {
                if characters == "n" {
                    self.selectRelativeHost(1)
                    return nil
                }
                if characters == "p" {
                    self.selectRelativeHost(-1)
                    return nil
                }
            }
            guard flags.isEmpty else { return event }
            if let scalar = characters.unicodeScalars.first,
               scalar.value >= 49, scalar.value <= 57
            {
                self.selectHost(at: Int(scalar.value - 49))
                return nil
            }
            switch event.keyCode {
            case 53: // escape
                self.hideDashboard()
                return nil
            case 125: // down
                self.selectRelativeHost(1)
                return nil
            case 126: // up
                self.selectRelativeHost(-1)
                return nil
            default:
                return event
            }
        }
    }

    @objc private func refreshClicked(_ sender: Any?) {
        onRefresh?()
    }

    private func selectHost(at index: Int) {
        guard states.indices.contains(index) else { return }
        let id = states[index].config.id
        guard id != selectedHostId else { return }
        onSelectHost?(id)
        announceSelection()
    }

    private func selectRelativeHost(_ delta: Int) {
        guard !states.isEmpty else { return }
        let currentIndex = states.firstIndex { $0.config.id == selectedHostId } ?? 0
        let count = states.count
        let nextIndex = (currentIndex + delta + count) % count
        selectHost(at: nextIndex)
    }

    private func announceSelection() {
        guard let id = selectedHostId,
              let state = states.first(where: { $0.config.id == id })
        else {
            return
        }
        let cpu = state.snapshot.map { ", CPU \(MonitorFormat.percent($0.cpu.usagePercent))" } ?? ""
        let memory = state.snapshot?.memory.map { ", memory \(MonitorFormat.percent($0.usedPercent))" } ?? ""
        let alerts = state.activeAlerts.isEmpty ? "" : ", \(state.activeAlerts.count) alerts"
        announce("\(state.config.name), \(state.connectivity.rawValue)\(cpu)\(memory)\(alerts)")
    }

    func announceAlert(_ alert: MonitorAlert) {
        announce("Alert: \(alert.title). \(alert.detail)")
    }

    private func announce(_ message: String) {
        guard let window = window else { return }
        NSAccessibility.post(
            element: window,
            notification: .announcementRequested,
            userInfo: [
                .announcement: message,
                .priority: NSAccessibilityPriorityLevel.medium.rawValue,
            ]
        )
    }

    // MARK: - NSWindowDelegate

    func windowDidBecomeKey(_ notification: Notification) {
        // Keep keyboard navigation working even after clicking a host row.
        if let window = window, window.firstResponder === window {
            window.makeFirstResponder(window.contentView)
        }
    }
}
