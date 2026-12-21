import AppKit
import KeyrivenMonitorKit
import UserNotifications

/// Owns the optional monitor feature on macOS: reads the user's
/// `monitor.json`, drives `MonitorEngine` (shared Rust core validation/alerts +
/// system SSH transport), manages the menu-bar status item, the dashboard
/// window, notifications and accessibility announcements. Monitoring is
/// disabled unless the user's config sets `"enabled": true`.
final class MonitorCoordinator: NSObject {
    private let configURL: URL
    private let transport: MonitorSSHTransport
    private let engine: MonitorEngine
    private let dashboard: MonitorWindowController
    private var statusItem: NSStatusItem?
    private var selectedHostId: String?
    private var config: MonitorConfig
    private var configError: String?
    private var notificationAuthorizationRequested = false

    override init() {
        let url = MonitorConfigLocation.defaultURL()
        configURL = url
        let (loaded, error) = Self.loadConfig(from: url)
        config = loaded
        configError = error
        transport = MonitorSSHTransport()
        engine = MonitorEngine(config: loaded, configError: error, transport: transport, callbackQueue: .main)
        dashboard = MonitorWindowController()
        super.init()

        selectedHostId = engine.orderedHostStates.first?.config.id
        dashboard.onRefresh = { [weak self] in self?.refreshAll() }
        dashboard.onSelectHost = { [weak self] hostId in self?.selectHost(hostId) }
        engine.onChange = { [weak self] _ in self?.stateChanged() }
        engine.onAlertRaised = { [weak self] alert, _ in self?.alertRaised(alert) }
        refreshDashboard()
    }

    deinit {
        removeStatusItem()
    }

    // MARK: - Config loading

    static func loadConfig(from url: URL) -> (MonitorConfig, String?) {
        let fallback = (try? MonitorCore.validateConfig(json: "{}")) ?? MonitorConfig()
        guard FileManager.default.fileExists(atPath: url.path) else {
            return (fallback, nil)
        }
        do {
            let data = try Data(contentsOf: url)
            guard let text = String(data: data, encoding: .utf8) else {
                return (fallback, "Configuration file is not valid UTF-8: \(url.path)")
            }
            let config = try MonitorCore.validateConfig(json: text)
            return (config, nil)
        } catch {
            let detail: String
            if let localized = error as? LocalizedError, let description = localized.errorDescription {
                detail = description
            } else {
                detail = error.localizedDescription
            }
            return (fallback, detail)
        }
    }

    // MARK: - Lifecycle

    func start() {
        reloadConfig()
    }

    func shutdown() {
        engine.stop()
        removeStatusItem()
        dashboard.hideDashboard()
    }

    private func reloadConfig() {
        let (loaded, error) = Self.loadConfig(from: configURL)
        config = loaded
        configError = error
        let statesBefore = engine.orderedHostStates
        if selectedHostId == nil
            || !loaded.hosts.contains(where: { $0.id == selectedHostId })
        {
            selectedHostId = loaded.hosts.first?.id ?? statesBefore.first?.config.id
        }
        engine.updateConfig(loaded, error: error)
        if loaded.enabled && error == nil {
            engine.start()
        }
        refreshDashboard()
        updateStatusItem()
    }

    /// ⌘R / Refresh button: reload the config file, then poll immediately.
    func refreshAll() {
        reloadConfig()
    }

    private func refreshDashboard() {
        let states = engine.orderedHostStates
        if let selectedHostId = selectedHostId,
           !states.contains(where: { $0.config.id == selectedHostId })
        {
            self.selectedHostId = states.first?.config.id
        }
        dashboard.apply(
            config: config,
            configError: configError,
            states: states,
            selectedHostId: selectedHostId,
            configPath: configURL.path
        )
    }

    private func stateChanged() {
        refreshDashboard()
        updateStatusItem()
    }

    private func selectHost(_ hostId: String) {
        guard engine.state(for: hostId) != nil else { return }
        selectedHostId = hostId
        refreshDashboard()
    }

    // MARK: - Dashboard and menu bar

    func showDashboard() {
        if !engine.isEnabled {
            // Pick up a config the user just created/enabled.
            reloadConfig()
        } else {
            refreshDashboard()
        }
        updateStatusItem()
        dashboard.showDashboard()
    }

    func toggleDashboard() {
        if dashboard.isVisible {
            dashboard.hideDashboard()
        } else {
            showDashboard()
        }
    }

    private func ensureStatusItem() -> NSStatusItem {
        if let existing = statusItem {
            return existing
        }
        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        if let button = item.button {
            button.target = self
            button.action = #selector(statusItemClicked(_:))
            button.sendAction(on: [.leftMouseUp, .rightMouseUp])
        }
        statusItem = item
        return item
    }

    private func removeStatusItem() {
        if let item = statusItem {
            NSStatusBar.system.removeStatusItem(item)
            statusItem = nil
        }
    }

    private func updateStatusItem() {
        guard engine.isEnabled else {
            removeStatusItem()
            return
        }
        let item = ensureStatusItem()
        guard let button = item.button else { return }
        let alerts = engine.activeAlerts
        let hasCritical = alerts.contains { $0.severity == "critical" }
        let symbolName = alerts.isEmpty ? "waveform.path.ecg" : "exclamationmark.triangle.fill"
        let configuration = NSImage.SymbolConfiguration(pointSize: 14.5, weight: .semibold)
        let image = (NSImage(systemSymbolName: symbolName, accessibilityDescription: nil)
            ?? NSImage(systemSymbolName: "gauge", accessibilityDescription: nil))?
            .withSymbolConfiguration(configuration)
        image?.isTemplate = true
        button.image = image
        button.contentTintColor = alerts.isEmpty
            ? nil
            : (hasCritical ? PaletteTheme.danger : PaletteTheme.warning)

        let states = engine.orderedHostStates
        let online = states.filter { $0.connectivity == .online }.count
        var summary: String
        if states.isEmpty {
            summary = "Keyriven Monitor: enabled, no hosts configured"
        } else {
            summary = "Keyriven Monitor: \(online) of \(states.count) hosts online"
        }
        if !alerts.isEmpty {
            summary += ", \(alerts.count) alert\(alerts.count == 1 ? "" : "s")"
        }
        button.toolTip = summary
        button.setAccessibilityLabel(summary)
    }

    private func makeStatusMenu() -> NSMenu {
        let menu = NSMenu()
        let open = NSMenuItem(
            title: "Open Keyriven Monitor",
            action: #selector(openFromMenu(_:)),
            keyEquivalent: ""
        )
        open.target = self
        menu.addItem(open)
        menu.addItem(NSMenuItem.separator())

        let states = engine.orderedHostStates
        if states.isEmpty {
            let empty = NSMenuItem(
                title: engine.isEnabled ? "No hosts configured" : "Monitoring is off",
                action: nil,
                keyEquivalent: ""
            )
            empty.isEnabled = false
            menu.addItem(empty)
        } else {
            for state in states {
                let statusText: String
                switch state.connectivity {
                case .online:
                    statusText = "Online"
                case .offline:
                    statusText = "Offline"
                case .unknown:
                    statusText = state.isPolling ? "Checking…" : "Not checked"
                }
                var title = "\(state.config.name) — \(statusText)"
                if !state.activeAlerts.isEmpty {
                    let suffix = state.activeAlerts.count == 1 ? "alert" : "alerts"
                    title += " · \(state.activeAlerts.count) \(suffix)"
                }
                let item = NSMenuItem(
                    title: title,
                    action: #selector(selectHostFromMenu(_:)),
                    keyEquivalent: ""
                )
                item.target = self
                item.representedObject = state.config.id
                menu.addItem(item)
            }
        }
        menu.addItem(NSMenuItem.separator())
        let refresh = NSMenuItem(
            title: "Refresh Now",
            action: #selector(refreshFromMenu(_:)),
            keyEquivalent: "r"
        )
        refresh.target = self
        refresh.keyEquivalentModifierMask = [.command]
        menu.addItem(refresh)
        menu.addItem(NSMenuItem.separator())
        let quit = NSMenuItem(
            title: "Quit Keyriven",
            action: #selector(quitFromMenu(_:)),
            keyEquivalent: ""
        )
        quit.target = self
        menu.addItem(quit)
        return menu
    }

    @objc private func statusItemClicked(_ sender: NSStatusBarButton) {
        let event = NSApp.currentEvent
        let secondary = event?.type == .rightMouseUp
            || event?.type == .rightMouseDown
            || (event?.modifierFlags.contains(.control) ?? false)
        if secondary, let item = statusItem {
            item.menu = makeStatusMenu()
            item.button?.performClick(nil)
            item.menu = nil
        } else {
            toggleDashboard()
        }
    }

    @objc private func openFromMenu(_ sender: Any?) {
        showDashboard()
    }

    @objc private func selectHostFromMenu(_ sender: NSMenuItem) {
        if let hostId = sender.representedObject as? String {
            selectHost(hostId)
        }
        showDashboard()
    }

    @objc private func refreshFromMenu(_ sender: Any?) {
        refreshAll()
    }

    @objc private func quitFromMenu(_ sender: Any?) {
        NSApp.terminate(nil)
    }

    // MARK: - Alerts

    private func alertRaised(_ alert: MonitorAlert) {
        dashboard.announceAlert(alert)
        postUserNotification(alert)
    }

    /// User notifications are only requested after an opt-in alert actually
    /// fires (never during startup), and only for the bundled app.
    private func postUserNotification(_ alert: MonitorAlert) {
        guard Bundle.main.bundleIdentifier != nil else { return }
        let center = UNUserNotificationCenter.current()
        let deliver = {
            let content = UNMutableNotificationContent()
            content.title = alert.title
            content.body = alert.detail
            content.sound = .default
            let identifier = "keyriven-monitor-\(alert.id)-\(Int(Date().timeIntervalSince1970))"
            let request = UNNotificationRequest(identifier: identifier, content: content, trigger: nil)
            center.add(request, withCompletionHandler: nil)
        }
        if notificationAuthorizationRequested {
            deliver()
            return
        }
        notificationAuthorizationRequested = true
        center.requestAuthorization(options: [.alert, .sound]) { granted, _ in
            guard granted else { return }
            DispatchQueue.main.async {
                deliver()
            }
        }
    }
}
