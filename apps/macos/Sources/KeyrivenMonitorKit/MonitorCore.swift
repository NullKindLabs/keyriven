import CKeyrivenCore
import Foundation

/// Errors surfaced when the shared Rust monitor core rejects or cannot decode
/// a request. All validation and alert logic lives in Rust.
public enum MonitorCoreError: Error, LocalizedError, Equatable {
    case invalidInput(String)
    case coreUnavailable
    case decodingFailed(String)

    public var errorDescription: String? {
        switch self {
        case .invalidInput(let message):
            return message
        case .coreUnavailable:
            return "The shared Keyriven core is unavailable."
        case .decodingFailed(let message):
            return "The shared Keyriven core returned an unexpected response: \(message)"
        }
    }
}

/// Swift wrapper over the monitor entry points in `keyriven_core.h`. Every
/// call frees its returned string with `keyriven_core_string_free`.
public enum MonitorCore {
    public static func validateConfig(json: String) throws -> MonitorConfig {
        let raw = json.withCString { keyriven_core_monitor_config($0) }
        let envelope: MonitorConfigEnvelope = try decode(MonitorConfigEnvelope.self, from: raw)
        guard envelope.ok, let config = envelope.config else {
            throw MonitorCoreError.invalidInput(envelope.error ?? "Invalid monitor configuration")
        }
        return config
    }

    public static func parseSnapshot(json: String) throws -> HostSnapshot {
        let raw = json.withCString { keyriven_core_monitor_snapshot($0) }
        let envelope: MonitorSnapshotEnvelope = try decode(MonitorSnapshotEnvelope.self, from: raw)
        guard envelope.ok, let snapshot = envelope.snapshot else {
            throw MonitorCoreError.invalidInput(envelope.error ?? "Invalid metrics snapshot")
        }
        return snapshot
    }

    public static func evaluateAlerts(
        alerts: MonitorAlertSettings,
        hostId: String,
        hostName: String,
        reachable: Bool,
        snapshot: HostSnapshot?,
        previousActive: [String]
    ) throws -> AlertEvaluation {
        let request = MonitorAlertsRequest(
            alerts: alerts,
            hostId: hostId,
            hostName: hostName,
            reachable: reachable,
            snapshot: snapshot,
            previousActive: previousActive
        )
        let data: Data
        do {
            data = try JSONEncoder().encode(request)
        } catch {
            throw MonitorCoreError.decodingFailed("could not encode alert request")
        }
        guard let json = String(data: data, encoding: .utf8) else {
            throw MonitorCoreError.decodingFailed("could not encode alert request")
        }
        let raw = json.withCString { keyriven_core_monitor_alerts($0) }
        let envelope: MonitorAlertsEnvelope = try decode(MonitorAlertsEnvelope.self, from: raw)
        guard envelope.ok else {
            throw MonitorCoreError.invalidInput(envelope.error ?? "Alert evaluation failed")
        }
        return AlertEvaluation(
            active: envelope.active ?? [],
            raised: envelope.raised ?? [],
            cleared: envelope.cleared ?? []
        )
    }

    private static func decode<T: Decodable>(
        _ type: T.Type,
        from raw: UnsafeMutablePointer<CChar>?
    ) throws -> T {
        guard let raw = raw else {
            throw MonitorCoreError.coreUnavailable
        }
        defer { keyriven_core_string_free(raw) }
        let data = Data(String(cString: raw).utf8)
        do {
            return try JSONDecoder().decode(type, from: data)
        } catch {
            throw MonitorCoreError.decodingFailed("malformed envelope")
        }
    }
}

/// Location of the user-owned monitor configuration. The default is inside
/// Keyriven's Application Support folder on macOS; `KEYRIVEN_MONITOR_CONFIG`
/// overrides it for advanced setups and tests. Missing files mean the default
/// disabled configuration.
public enum MonitorConfigLocation {
    public static let environmentOverride = "KEYRIVEN_MONITOR_CONFIG"

    public static func defaultURL(
        environment: [String: String] = ProcessInfo.processInfo.environment,
        home: URL = FileManager.default.homeDirectoryForCurrentUser
    ) -> URL {
        if let override = environment[environmentOverride]?
            .trimmingCharacters(in: .whitespacesAndNewlines),
           !override.isEmpty
        {
            if override == "~" {
                return home
            }
            if override.hasPrefix("~/") {
                return home.appendingPathComponent(String(override.dropFirst(2)))
            }
            return URL(fileURLWithPath: override)
        }
        return home
            .appendingPathComponent("Library/Application Support", isDirectory: true)
            .appendingPathComponent("Keyriven", isDirectory: true)
            .appendingPathComponent("monitor.json")
    }
}
