import Foundation

/// User-owned monitor configuration. Decoded from the normalized JSON produced
/// by the shared Rust core (`MonitorCore.validateConfig`), which owns defaults,
/// clamping and validation. Monitoring is off by default.
public struct MonitorConfig: Codable, Equatable {
    public var enabled: Bool
    public var pollIntervalSeconds: Int
    public var sshTimeoutSeconds: Int
    public var historyPoints: Int
    public var topProcessCount: Int
    public var hosts: [MonitorHostConfig]
    public var alerts: MonitorAlertSettings

    public init(
        enabled: Bool = false,
        pollIntervalSeconds: Int = 10,
        sshTimeoutSeconds: Int = 8,
        historyPoints: Int = 60,
        topProcessCount: Int = 5,
        hosts: [MonitorHostConfig] = [],
        alerts: MonitorAlertSettings = MonitorAlertSettings()
    ) {
        self.enabled = enabled
        self.pollIntervalSeconds = pollIntervalSeconds
        self.sshTimeoutSeconds = sshTimeoutSeconds
        self.historyPoints = historyPoints
        self.topProcessCount = topProcessCount
        self.hosts = hosts
        self.alerts = alerts
    }
}

public struct MonitorHostConfig: Codable, Equatable {
    public var id: String
    public var name: String
    public var sshAlias: String
    public var remoteCommand: String

    public init(
        id: String,
        name: String,
        sshAlias: String,
        remoteCommand: String = "keyriven-monitor"
    ) {
        self.id = id
        self.name = name
        self.sshAlias = sshAlias
        self.remoteCommand = remoteCommand
    }
}

public struct MonitorAlertSettings: Codable, Equatable {
    public var overheating: TemperatureAlertSettings
    public var memory: MemoryAlertSettings
    public var disconnect: DisconnectAlertSettings

    public init(
        overheating: TemperatureAlertSettings = TemperatureAlertSettings(),
        memory: MemoryAlertSettings = MemoryAlertSettings(),
        disconnect: DisconnectAlertSettings = DisconnectAlertSettings()
    ) {
        self.overheating = overheating
        self.memory = memory
        self.disconnect = disconnect
    }
}

public struct TemperatureAlertSettings: Codable, Equatable {
    public var enabled: Bool
    public var temperatureC: Double

    public init(enabled: Bool = false, temperatureC: Double = 85) {
        self.enabled = enabled
        self.temperatureC = temperatureC
    }
}

public struct MemoryAlertSettings: Codable, Equatable {
    public var enabled: Bool
    public var usedPercent: Double

    public init(enabled: Bool = false, usedPercent: Double = 90) {
        self.enabled = enabled
        self.usedPercent = usedPercent
    }
}

public struct DisconnectAlertSettings: Codable, Equatable {
    public var enabled: Bool

    public init(enabled: Bool = false) {
        self.enabled = enabled
    }
}

public struct HostIdentity: Codable, Equatable {
    public var hostname: String
    public var kernel: String
    public var os: String
    public var uptimeSeconds: UInt64?
}

public struct CpuMetrics: Codable, Equatable {
    public var usagePercent: Double
    public var load1: Double
    public var load5: Double
    public var load15: Double
    public var cores: Int
    public var temperatureC: Double?
}

public struct MemoryMetrics: Codable, Equatable {
    public var totalBytes: UInt64
    public var usedBytes: UInt64
    public var availableBytes: UInt64
    public var usedPercent: Double
}

public struct SwapMetrics: Codable, Equatable {
    public var totalBytes: UInt64
    public var usedBytes: UInt64
    public var freeBytes: UInt64
    public var usedPercent: Double
}

public struct DiskMetrics: Codable, Equatable {
    public var mount: String
    public var totalBytes: UInt64
    public var usedBytes: UInt64
    public var freeBytes: UInt64
    public var usedPercent: Double
}

public struct BatteryMetrics: Codable, Equatable {
    public var present: Bool
    public var capacityPercent: Double?
    public var status: String
    public var charging: Bool
    public var healthPercent: Double?
    public var energyFullWh: Double?
    public var energyDesignWh: Double?
    public var cycleCount: Int?
}

public struct NetworkMetrics: Codable, Equatable {
    public var rxBytesPerSec: Double
    public var txBytesPerSec: Double
    public var rxBytesTotal: UInt64
    public var txBytesTotal: UInt64
    public var interfaces: [String]
}

public struct ProcessMetrics: Codable, Equatable {
    public var pid: Int
    public var name: String
    public var cpuPercent: Double
    public var memoryPercent: Double
    public var rssBytes: UInt64
}

/// One read-only metrics snapshot validated by the shared Rust core.
public struct HostSnapshot: Codable, Equatable {
    public var schemaVersion: Int
    public var collectedAt: UInt64
    public var host: HostIdentity
    public var cpu: CpuMetrics
    public var memory: MemoryMetrics?
    public var swap: SwapMetrics?
    public var disk: DiskMetrics?
    public var battery: BatteryMetrics?
    public var network: NetworkMetrics?
    public var processes: [ProcessMetrics]
    public var missing: [String]
}

public struct MonitorAlert: Codable, Equatable, Identifiable {
    public var kind: String
    public var hostId: String
    public var title: String
    public var detail: String
    public var severity: String

    public var id: String { "\(hostId):\(kind)" }
}

public struct AlertEvaluation: Codable, Equatable {
    public var active: [MonitorAlert]
    public var raised: [MonitorAlert]
    public var cleared: [String]
}

struct MonitorConfigEnvelope: Codable {
    let ok: Bool
    let config: MonitorConfig?
    let error: String?
}

struct MonitorSnapshotEnvelope: Codable {
    let ok: Bool
    let snapshot: HostSnapshot?
    let error: String?
}

struct MonitorAlertsEnvelope: Codable {
    let ok: Bool
    let active: [MonitorAlert]?
    let raised: [MonitorAlert]?
    let cleared: [String]?
    let error: String?
}

struct MonitorAlertsRequest: Codable {
    let alerts: MonitorAlertSettings
    let hostId: String
    let hostName: String
    let reachable: Bool
    let snapshot: HostSnapshot?
    let previousActive: [String]
}
