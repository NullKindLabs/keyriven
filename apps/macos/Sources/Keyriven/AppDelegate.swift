import AppKit
import KeyrivenBridge

public final class AppDelegate: NSObject, NSApplicationDelegate {
    /// Set by `main.swift` when launched as `Keyriven --monitor` / `Keyriven monitor`.
    public var startInMonitor = false

    public override init() {
        super.init()
    }

    private var core: KeyrivenCore?
    private var controller: LauncherController?
    private var monitor: MonitorCoordinator?
    private let hotkeyManager = HotkeyManager()
    private let hotkeyStore = HotkeyPreferenceStore()
    private var settingsWindowController: SettingsWindowController?
    private var launcherSettingsController: LauncherSettingsWindowController?
    private var clipboardHistoryController: ClipboardHistoryWindowController?
    private var windowManager: WindowManagementCoordinator?
    private var windowSettingsController: WindowManagementSettingsWindowController?
    private let singleInstance = SingleInstance()
    private var statusItem: NSStatusItem?
    private var statusMenu: NSMenu?
    private var shortcutMenuItem: NSMenuItem?
    private var toggleObserver: NSObjectProtocol?
    private var showMonitorObserver: NSObjectProtocol?
    private var startupReady = false
    private var pendingToggleRequest = false
    private var pendingMonitorRequest = false

    public func applicationDidFinishLaunching(_ notification: Notification) {
        // Capture AI environment configuration now and remove secret env vars
        // from this process so child processes (e.g. Monitor SSH) never inherit them.
        AiRuntimeEnvironment.prepare()
        toggleObserver = DistributedNotificationCenter.default().addObserver(
            forName: SingleInstance.toggleNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            self?.requestToggleFromRunningInstance()
        }
        showMonitorObserver = DistributedNotificationCenter.default().addObserver(
            forName: SingleInstance.showMonitorNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            self?.requestMonitorFromRunningInstance()
        }

        guard singleInstance.acquire() else {
            if let observer = toggleObserver {
                DistributedNotificationCenter.default().removeObserver(observer)
                toggleObserver = nil
            }
            if let observer = showMonitorObserver {
                DistributedNotificationCenter.default().removeObserver(observer)
                showMonitorObserver = nil
            }
            SingleInstance.notifyRunningInstance(showMonitor: startInMonitor)
            NSApp.terminate(nil)
            return
        }

        guard let core = try? KeyrivenCore(usagePath: AppCatalog.usageURL().path) else {
            let alert = NSAlert()
            alert.alertStyle = .critical
            alert.messageText = "Keyriven could not start"
            alert.informativeText = "The bundled shared core component is missing or unreadable."
            alert.addButton(withTitle: "Quit")
            alert.runModal()
            NSApp.terminate(nil)
            return
        }
        self.core = core

        let cacheURL = AppCatalog.cacheURL()
        let cachedApps = AppCatalog.loadCache(from: cacheURL) ?? []
        let controller = LauncherController(core: core, apps: cachedApps)
        self.controller = controller
        let windowManager = WindowManagementCoordinator(core: core)
        self.windowManager = windowManager
        controller.windowManager = windowManager

        // Optional remote-monitoring feature. Off unless the user's config
        // enables it; never contacts a host during startup otherwise.
        let monitor = MonitorCoordinator()
        self.monitor = monitor
        controller.onOpenMonitor = { [weak self] in self?.monitor?.showDashboard() }
        monitor.start()

        buildMainMenu()
        buildStatusItem()

        let binding = hotkeyManager.start(
            onToggle: { [weak controller] in
                controller?.toggle()
            },
            preferred: hotkeyStore.load()
        )
        applyActiveShortcut(binding)
        windowManager.start(launcherHotkey: binding)
        if startInMonitor {
            monitor.showDashboard()
        } else {
            controller.showPalette()
        }
        refreshCatalogInBackground(cacheURL: cacheURL)

        startupReady = true
        if pendingMonitorRequest {
            pendingMonitorRequest = false
            monitor.showDashboard()
        }
        if pendingToggleRequest {
            pendingToggleRequest = false
            controller.showPalette()
        }
        singleInstance.markReady()
    }

    private func requestToggleFromRunningInstance() {
        if startupReady, let controller = controller {
            controller.toggle()
        } else {
            pendingToggleRequest = true
        }
    }

    private func requestMonitorFromRunningInstance() {
        if startupReady, let monitor = monitor {
            monitor.showDashboard()
        } else {
            pendingMonitorRequest = true
        }
    }

    public func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        controller?.showPalette()
        return false
    }

    public func applicationWillTerminate(_ notification: Notification) {
        startupReady = false
        pendingToggleRequest = false
        pendingMonitorRequest = false
        hotkeyManager.stop()
        settingsWindowController?.close()
        settingsWindowController = nil
        launcherSettingsController?.close()
        launcherSettingsController = nil
        clipboardHistoryController?.close()
        clipboardHistoryController = nil
        windowSettingsController?.close()
        windowSettingsController = nil
        windowManager?.stop()
        windowManager = nil
        controller?.shutdown()
        monitor?.shutdown()
        monitor = nil
        if let observer = toggleObserver {
            DistributedNotificationCenter.default().removeObserver(observer)
            toggleObserver = nil
        }
        if let observer = showMonitorObserver {
            DistributedNotificationCenter.default().removeObserver(observer)
            showMonitorObserver = nil
        }
        singleInstance.release()
        statusItem = nil
        statusMenu = nil
        shortcutMenuItem = nil
    }

    public func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        false
    }

    public func applicationSupportsSecureRestorableState(_ app: NSApplication) -> Bool {
        true
    }

    // MARK: - Catalog refresh

    private func refreshCatalogInBackground(cacheURL: URL) {
        DispatchQueue.global(qos: .userInitiated).async {
            let apps = AppCatalog.scan()
            AppCatalog.saveCache(apps, to: cacheURL)
            DispatchQueue.main.async { [weak self] in
                self?.controller?.setApps(apps)
            }
        }
    }

    // MARK: - Menus and status item

    private func buildMainMenu() {
        let mainMenu = NSMenu()

        let appItem = NSMenuItem()
        mainMenu.addItem(appItem)
        let appMenu = NSMenu()
        appMenu.addItem(Self.makeSettingsMenuItem(target: self))
        let snippetsItem = NSMenuItem(
            title: "Snippets & Quicklinks…",
            action: #selector(openSnippetsAndQuicklinks(_:)),
            keyEquivalent: ""
        )
        snippetsItem.target = self
        appMenu.addItem(snippetsItem)
        let clipboardItem = NSMenuItem(
            title: "Clipboard History…",
            action: #selector(openClipboardHistory(_:)),
            keyEquivalent: ""
        )
        clipboardItem.target = self
        appMenu.addItem(clipboardItem)
        let windowItem = NSMenuItem(
            title: "Window Management…",
            action: #selector(openWindowManagement(_:)),
            keyEquivalent: ""
        )
        windowItem.target = self
        appMenu.addItem(windowItem)
        appMenu.addItem(NSMenuItem.separator())
        appMenu.addItem(
            withTitle: "Hide Keyriven",
            action: #selector(NSApplication.hide(_:)),
            keyEquivalent: "h"
        )
        appMenu.addItem(NSMenuItem.separator())
        appMenu.addItem(
            withTitle: "Quit Keyriven",
            action: #selector(NSApplication.terminate(_:)),
            keyEquivalent: "q"
        )
        appItem.submenu = appMenu

        let editItem = NSMenuItem()
        mainMenu.addItem(editItem)
        let editMenu = NSMenu(title: "Edit")
        editMenu.addItem(withTitle: "Undo", action: Selector(("undo:")), keyEquivalent: "z")
        let redoItem = NSMenuItem(title: "Redo", action: Selector(("redo:")), keyEquivalent: "z")
        redoItem.keyEquivalentModifierMask = [.command, .shift]
        editMenu.addItem(redoItem)
        editMenu.addItem(NSMenuItem.separator())
        editMenu.addItem(withTitle: "Cut", action: Selector(("cut:")), keyEquivalent: "x")
        editMenu.addItem(withTitle: "Copy", action: Selector(("copy:")), keyEquivalent: "c")
        editMenu.addItem(withTitle: "Paste", action: Selector(("paste:")), keyEquivalent: "v")
        editMenu.addItem(NSMenuItem.separator())
        editMenu.addItem(withTitle: "Select All", action: Selector(("selectAll:")), keyEquivalent: "a")
        editItem.submenu = editMenu

        NSApp.mainMenu = mainMenu
    }

    private func buildStatusItem() {
        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        if let button = item.button {
            let configuration = NSImage.SymbolConfiguration(pointSize: 15, weight: .semibold)
            let image = NSImage(systemSymbolName: "magnifyingglass", accessibilityDescription: "Keyriven")?
                .withSymbolConfiguration(configuration)
            image?.isTemplate = true
            button.image = image
            button.toolTip = "Keyriven"
            button.setAccessibilityLabel("Keyriven")
            button.target = self
            button.action = #selector(statusItemClicked(_:))
            button.sendAction(on: [.leftMouseUp, .rightMouseUp])
        }

        let menu = NSMenu()
        let shortcutItem = NSMenuItem(title: "Shortcut: …", action: nil, keyEquivalent: "")
        shortcutItem.isEnabled = false
        menu.addItem(shortcutItem)
        menu.addItem(NSMenuItem.separator())
        let openItem = NSMenuItem(title: "Open Keyriven", action: #selector(openFromMenu(_:)), keyEquivalent: "")
        openItem.target = self
        menu.addItem(openItem)
        let monitorItem = NSMenuItem(title: "Open Monitor", action: #selector(openMonitorFromMenu(_:)), keyEquivalent: "")
        monitorItem.target = self
        menu.addItem(monitorItem)
        menu.addItem(Self.makeSettingsMenuItem(target: self))
        let snippetsItem = NSMenuItem(
            title: "Snippets & Quicklinks…",
            action: #selector(openSnippetsAndQuicklinks(_:)),
            keyEquivalent: ""
        )
        snippetsItem.target = self
        menu.addItem(snippetsItem)
        let clipboardItem = NSMenuItem(
            title: "Clipboard History…",
            action: #selector(openClipboardHistory(_:)),
            keyEquivalent: ""
        )
        clipboardItem.target = self
        menu.addItem(clipboardItem)
        let windowItem = NSMenuItem(
            title: "Window Management…",
            action: #selector(openWindowManagement(_:)),
            keyEquivalent: ""
        )
        windowItem.target = self
        menu.addItem(windowItem)
        menu.addItem(NSMenuItem.separator())
        let quitItem = NSMenuItem(title: "Quit Keyriven", action: #selector(quitFromMenu(_:)), keyEquivalent: "")
        quitItem.target = self
        menu.addItem(quitItem)

        shortcutMenuItem = shortcutItem
        statusMenu = menu
        statusItem = item
    }

    static func makeSettingsMenuItem(target: AnyObject?) -> NSMenuItem {
        let item = NSMenuItem(
            title: "Settings…",
            action: #selector(AppDelegate.openSettings(_:)),
            keyEquivalent: ","
        )
        item.keyEquivalentModifierMask = [.command]
        item.target = target
        item.setAccessibilityLabel("Settings")
        return item
    }

    private func applyActiveShortcut(_ binding: HotkeyBinding?) {
        controller?.setShortcut(binding)
        windowManager?.updateLauncherHotkey(binding)
        updateShortcutPresentation(binding)
    }

    private func updateShortcutPresentation(_ binding: HotkeyBinding?) {
        if let binding = binding {
            shortcutMenuItem?.title = "Shortcut: \(binding.displayName)"
            statusItem?.button?.toolTip = "Keyriven (\(binding.displayName))"
            statusItem?.button?.setAccessibilityLabel("Keyriven, global shortcut \(binding.displayName)")
        } else {
            shortcutMenuItem?.title = "Shortcut: unavailable"
            statusItem?.button?.toolTip = "Keyriven (no global shortcut)"
            statusItem?.button?.setAccessibilityLabel("Keyriven, no global shortcut")
        }
    }

    @objc func openSettings(_ sender: Any?) {
        controller?.hidePalette()
        if settingsWindowController == nil {
            let settings = SettingsWindowController(
                manager: hotkeyManager,
                store: hotkeyStore,
                onBindingChanged: { [weak self] binding in
                    self?.applyActiveShortcut(binding)
                }
            )
            settingsWindowController = settings
        }
        settingsWindowController?.present()
    }

    @objc func openSnippetsAndQuicklinks(_ sender: Any?) {
        guard let core = core else { return }
        controller?.hidePalette()
        if launcherSettingsController == nil {
            launcherSettingsController = LauncherSettingsWindowController(
                core: core,
                onChanged: { [weak self] in
                    self?.controller?.reloadPersonalization()
                }
            )
        }
        launcherSettingsController?.present()
    }

    @objc func openClipboardHistory(_ sender: Any?) {
        guard let core = core else { return }
        controller?.hidePalette()
        if clipboardHistoryController == nil {
            clipboardHistoryController = ClipboardHistoryWindowController(
                core: core,
                onChanged: { [weak self] in
                    self?.controller?.reloadPersonalization()
                }
            )
        }
        clipboardHistoryController?.present()
    }

    @objc func openWindowManagement(_ sender: Any?) {
        guard let windowManager = windowManager else { return }
        controller?.hidePalette()
        if windowSettingsController == nil {
            windowSettingsController = WindowManagementSettingsWindowController(coordinator: windowManager)
        }
        windowSettingsController?.present()
    }

    @objc private func statusItemClicked(_ sender: NSStatusBarButton) {
        let event = NSApp.currentEvent
        let secondary = event?.type == .rightMouseUp
            || event?.type == .rightMouseDown
            || (event?.modifierFlags.contains(.control) ?? false)
        if secondary, let menu = statusMenu, let item = statusItem {
            item.menu = menu
            item.button?.performClick(nil)
            item.menu = nil
        } else {
            controller?.toggle()
        }
    }

    @objc private func openFromMenu(_ sender: Any?) {
        controller?.showPalette()
    }

    @objc private func openMonitorFromMenu(_ sender: Any?) {
        monitor?.showDashboard()
    }

    @objc private func quitFromMenu(_ sender: Any?) {
        NSApp.terminate(nil)
    }
}
