import CKeyrivenCore
import Foundation

public struct CoreRect: Codable, Equatable {
    public var x: Int32
    public var y: Int32
    public var width: Int32
    public var height: Int32

    public init(x: Int32, y: Int32, width: Int32, height: Int32) {
        self.x = x
        self.y = y
        self.width = width
        self.height = height
    }
}

public struct CoreMonitorInfo: Codable, Equatable {
    public var id: String
    public var name: String
    public var frame: CoreRect
    public var workArea: CoreRect
    public var scaleFactor: Double
    public var primary: Bool

    public init(
        id: String,
        name: String,
        frame: CoreRect,
        workArea: CoreRect,
        scaleFactor: Double = 1.0,
        primary: Bool = false
    ) {
        self.id = id
        self.name = name
        self.frame = frame
        self.workArea = workArea
        self.scaleFactor = scaleFactor
        self.primary = primary
    }
}

public struct CoreWindowInfo: Codable, Equatable, Identifiable {
    public var id: String
    public var pid: UInt32?
    public var appName: String
    public var title: String
    public var frame: CoreRect
    public var monitorId: String
    public var minimized: Bool
    public var maximized: Bool
    public var active: Bool
    public var normal: Bool
    public var resizable: Bool
    public var closable: Bool
    public var minimizable: Bool
    public var isSelf: Bool

    public init(
        id: String,
        pid: UInt32? = nil,
        appName: String = "",
        title: String = "",
        frame: CoreRect = CoreRect(x: 0, y: 0, width: 0, height: 0),
        monitorId: String = "",
        minimized: Bool = false,
        maximized: Bool = false,
        active: Bool = false,
        normal: Bool = true,
        resizable: Bool = true,
        closable: Bool = true,
        minimizable: Bool = true,
        isSelf: Bool = false
    ) {
        self.id = id
        self.pid = pid
        self.appName = appName
        self.title = title
        self.frame = frame
        self.monitorId = monitorId
        self.minimized = minimized
        self.maximized = maximized
        self.active = active
        self.normal = normal
        self.resizable = resizable
        self.closable = closable
        self.minimizable = minimizable
        self.isSelf = isSelf
    }
}

public struct CoreWindowSnapshot: Codable, Equatable {
    public var windows: [CoreWindowInfo]
    public var monitors: [CoreMonitorInfo]
    public var activeWindowId: String?
    public var selfPid: UInt32?
    public var selfWindowIds: [String]
    public var physicalCoordinates: Bool

    public init(
        windows: [CoreWindowInfo],
        monitors: [CoreMonitorInfo],
        activeWindowId: String? = nil,
        selfPid: UInt32? = nil,
        selfWindowIds: [String] = [],
        physicalCoordinates: Bool = false
    ) {
        self.windows = windows
        self.monitors = monitors
        self.activeWindowId = activeWindowId
        self.selfPid = selfPid
        self.selfWindowIds = selfWindowIds
        self.physicalCoordinates = physicalCoordinates
    }
}

public struct CoreWindowSettings: Codable, Equatable {
    public var enabled: Bool
    public var shortcuts: [String: String]
    public var includeMinimizedInSwitcher: Bool

    public init(
        enabled: Bool = false,
        shortcuts: [String: String] = [:],
        includeMinimizedInSwitcher: Bool = true
    ) {
        self.enabled = enabled
        self.shortcuts = shortcuts
        self.includeMinimizedInSwitcher = includeMinimizedInSwitcher
    }
}

public struct CoreOperationCapability: Codable, Equatable {
    public var op: String
    public var status: String
    public var reason: String
    public var guidance: String
}

public struct CoreCapabilityReport: Codable, Equatable {
    public var platform: String
    public var sessionType: String
    public var desktop: String
    public var backend: String
    public var summary: String
    public var setupGuidance: String
    public var operations: [CoreOperationCapability]
}

public struct CoreOccupiedShortcut: Codable, Equatable {
    public var chord: String
    public var source: String

    public init(chord: String, source: String) {
        self.chord = chord
        self.source = source
    }
}

public struct CorePlannedShortcut: Codable, Equatable {
    public var action: String
    public var label: String
    public var binding: String
    public var display: String
    public var gsettings: String
    public var status: String
    public var conflictReason: String?
}

public struct CoreWindowCommandPlan: Codable, Equatable {
    public var kind: String
    public var windowId: String
    public var targetFrame: CoreRect?
    public var targetMonitorId: String?
    public var targetScale: Double?
    public var unmaximize: Bool?
    public var unminimize: Bool?

    public init(
        kind: String,
        windowId: String,
        targetFrame: CoreRect? = nil,
        targetMonitorId: String? = nil,
        targetScale: Double? = nil,
        unmaximize: Bool? = nil,
        unminimize: Bool? = nil
    ) {
        self.kind = kind
        self.windowId = windowId
        self.targetFrame = targetFrame
        self.targetMonitorId = targetMonitorId
        self.targetScale = targetScale
        self.unmaximize = unmaximize
        self.unminimize = unminimize
    }
}

public struct CoreSwitcherView: Codable, Equatable {
    public var active: Bool
    public var selectedIndex: Int
    public var selectedId: String?
    public var items: [CoreWindowInfo]
}

public struct CoreSwitcherDecision: Codable, Equatable {
    public var status: String
    public var windowId: String?
    public var reason: String?
}

public struct CoreWindowContextAction: Codable, Equatable {
    public var id: String
    public var label: String
    public var kind: String
    public var enabled: Bool
    public var disabledReason: String?
}

public struct CoreScoredWindow: Codable, Equatable {
    public var score: Int64
    public var window: CoreWindowInfo
}

private struct WmSettingsGetEnvelope: Decodable {
    let ok: Bool
    let settings: CoreWindowSettings?
    let defaults: CoreWindowSettings?
    let diagnostic: String?
    let error: String?
}

private struct WmSettingsSetEnvelope: Decodable {
    let ok: Bool
    let settings: CoreWindowSettings?
    let error: String?
}

private struct WmCapabilitiesEnvelope: Decodable {
    let ok: Bool
    let capabilities: CoreCapabilityReport?
    let error: String?
}

private struct WmSnapshotEnvelope: Decodable {
    let ok: Bool
    let windowCount: Int?
    let error: String?
}

private struct WmPlanShortcutsEnvelope: Decodable {
    let ok: Bool
    let shortcuts: [CorePlannedShortcut]?
    let error: String?
}

private struct WmPlanActionEnvelope: Decodable {
    let ok: Bool
    let plan: CoreWindowCommandPlan?
    let error: String?
}

private struct WmSwitcherEnvelope: Decodable {
    let ok: Bool
    let view: CoreSwitcherView?
    let decision: CoreSwitcherDecision?
    let error: String?
}

private struct WmContextActionsEnvelope: Decodable {
    let ok: Bool
    let actions: [CoreWindowContextAction]?
    let error: String?
}

private struct WmSearchEnvelope: Decodable {
    let ok: Bool
    let results: [CoreScoredWindow]?
    let error: String?
}

private struct WmPlatformPayload: Encodable {
    let platform: String
}

private struct WmCapabilitiesRequestPayload: Encodable {
    let platform: String
    let accessibilityGranted: Bool
}

private struct WmPlanShortcutsPayload: Encodable {
    let platform: String
    let launcherHotkey: String?
    let occupied: [CoreOccupiedShortcut]
}

private struct WmPlanActionPayload: Encodable {
    let windowId: String?
    let action: String
}

private struct WmSwitcherPayload: Encodable {
    let op: String
    let reverse: Bool
}

private struct WmSearchPayload: Encodable {
    let query: String
    let maxResults: Int
}

extension KeyrivenCore {
    private func decodeCString<T: Decodable>(_ raw: UnsafeMutablePointer<CChar>?, call: String) throws -> T {
        guard let raw = raw else {
            throw KeyrivenCoreError.callFailed(call)
        }
        defer { keyriven_core_string_free(raw) }
        guard let data = String(cString: raw).data(using: .utf8) else {
            throw KeyrivenCoreError.callFailed(call)
        }
        do {
            return try JSONDecoder().decode(T.self, from: data)
        } catch {
            throw KeyrivenCoreError.callFailed(call)
        }
    }

    public func wmSettingsGet(platform: String = "macos") throws -> (settings: CoreWindowSettings, defaults: CoreWindowSettings, diagnostic: String?) {
        let json = try Self.encodeJSON(WmPlatformPayload(platform: platform))
        let envelope: WmSettingsGetEnvelope = try json.withCString { ptr in
            try decodeCString(withRawHandle { keyriven_core_wm_settings_get($0, ptr) }, call: "wm_settings_get")
        }
        guard envelope.ok, let settings = envelope.settings, let defaults = envelope.defaults else {
            throw KeyrivenAiFailure(envelope.error ?? "Window-management settings are unavailable")
        }
        return (settings, defaults, envelope.diagnostic)
    }

    @discardableResult
    public func wmSettingsSet(_ settings: CoreWindowSettings) throws -> CoreWindowSettings {
        let json = try Self.encodeJSON(settings)
        let envelope: WmSettingsSetEnvelope = try json.withCString { ptr in
            try decodeCString(withRawHandle { keyriven_core_wm_settings_set($0, ptr) }, call: "wm_settings_set")
        }
        guard envelope.ok, let saved = envelope.settings else {
            throw KeyrivenAiFailure(envelope.error ?? "Window-management settings could not be saved")
        }
        return saved
    }

    public func wmSetCapabilities(platform: String = "macos", accessibilityGranted: Bool) throws -> CoreCapabilityReport {
        let json = try Self.encodeJSON(
            WmCapabilitiesRequestPayload(platform: platform, accessibilityGranted: accessibilityGranted)
        )
        let envelope: WmCapabilitiesEnvelope = try json.withCString { ptr in
            try decodeCString(withRawHandle { keyriven_core_wm_capabilities($0, ptr) }, call: "wm_capabilities")
        }
        guard envelope.ok, let report = envelope.capabilities else {
            throw KeyrivenAiFailure(envelope.error ?? "Window-management capabilities are unavailable")
        }
        return report
    }

    @discardableResult
    public func wmSetSnapshot(_ snapshot: CoreWindowSnapshot) throws -> Int {
        let json = try Self.encodeJSON(snapshot)
        let envelope: WmSnapshotEnvelope = try json.withCString { ptr in
            try decodeCString(withRawHandle { keyriven_core_wm_set_snapshot($0, ptr) }, call: "wm_set_snapshot")
        }
        guard envelope.ok, let count = envelope.windowCount else {
            throw KeyrivenAiFailure(envelope.error ?? "Window snapshot could not be updated")
        }
        return count
    }

    public func wmPlanShortcuts(
        platform: String = "macos",
        launcherHotkey: String?,
        occupied: [CoreOccupiedShortcut]
    ) throws -> [CorePlannedShortcut] {
        let json = try Self.encodeJSON(
            WmPlanShortcutsPayload(platform: platform, launcherHotkey: launcherHotkey, occupied: occupied)
        )
        let envelope: WmPlanShortcutsEnvelope = try json.withCString { ptr in
            try decodeCString(withRawHandle { keyriven_core_wm_plan_shortcuts($0, ptr) }, call: "wm_plan_shortcuts")
        }
        guard envelope.ok, let shortcuts = envelope.shortcuts else {
            throw KeyrivenAiFailure(envelope.error ?? "Shortcut planning failed")
        }
        return shortcuts
    }

    public func wmPlanAction(windowId: String?, action: String) throws -> CoreWindowCommandPlan {
        let json = try Self.encodeJSON(WmPlanActionPayload(windowId: windowId, action: action))
        let envelope: WmPlanActionEnvelope = try json.withCString { ptr in
            try decodeCString(withRawHandle { keyriven_core_wm_plan_action($0, ptr) }, call: "wm_plan_action")
        }
        guard envelope.ok, let plan = envelope.plan else {
            throw KeyrivenAiFailure(envelope.error ?? "Window action could not be planned")
        }
        return plan
    }

    public func wmSwitcher(op: String, reverse: Bool = false) throws -> (view: CoreSwitcherView?, decision: CoreSwitcherDecision?) {
        let json = try Self.encodeJSON(WmSwitcherPayload(op: op, reverse: reverse))
        let envelope: WmSwitcherEnvelope = try json.withCString { ptr in
            try decodeCString(withRawHandle { keyriven_core_wm_switcher($0, ptr) }, call: "wm_switcher")
        }
        guard envelope.ok else {
            throw KeyrivenAiFailure(envelope.error ?? "Window switcher failed")
        }
        return (envelope.view, envelope.decision)
    }

    public func wmContextActions(windowId: String) throws -> [CoreWindowContextAction] {
        let envelope: WmContextActionsEnvelope = try windowId.withCString { ptr in
            try decodeCString(withRawHandle { keyriven_core_wm_context_actions($0, ptr) }, call: "wm_context_actions")
        }
        guard envelope.ok, let actions = envelope.actions else {
            throw KeyrivenAiFailure(envelope.error ?? "Window actions are unavailable")
        }
        return actions
    }

    public func wmSearch(query: String, maxResults: Int = 8) throws -> [CoreScoredWindow] {
        let json = try Self.encodeJSON(WmSearchPayload(query: query, maxResults: maxResults))
        let envelope: WmSearchEnvelope = try json.withCString { ptr in
            try decodeCString(withRawHandle { keyriven_core_wm_search($0, ptr) }, call: "wm_search")
        }
        guard envelope.ok, let results = envelope.results else {
            throw KeyrivenAiFailure(envelope.error ?? "Window search failed")
        }
        return results
    }

    private static func encodeJSON<T: Encodable>(_ value: T) throws -> String {
        let data = try JSONEncoder().encode(value)
        guard let text = String(data: data, encoding: .utf8) else {
            throw KeyrivenCoreError.encodingFailed
        }
        return text
    }
}
