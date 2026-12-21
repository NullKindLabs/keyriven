import Foundation
import XCTest
@testable import KeyrivenMonitorKit

final class MonitorCoreTests: XCTestCase {
    func testDefaultConfigIsOffWithNoHostsOrAlerts() throws {
        let config = try MonitorCore.validateConfig(json: "{}")
        XCTAssertFalse(config.enabled)
        XCTAssertTrue(config.hosts.isEmpty)
        XCTAssertEqual(config.pollIntervalSeconds, 10)
        XCTAssertEqual(config.sshTimeoutSeconds, 8)
        XCTAssertEqual(config.historyPoints, 60)
        XCTAssertEqual(config.topProcessCount, 5)
        XCTAssertFalse(config.alerts.overheating.enabled)
        XCTAssertEqual(config.alerts.overheating.temperatureC, 85)
        XCTAssertFalse(config.alerts.memory.enabled)
        XCTAssertEqual(config.alerts.memory.usedPercent, 90)
        XCTAssertFalse(config.alerts.disconnect.enabled)
    }

    func testConfigClampsBoundsAndRejectsUnsafeHosts() throws {
        let config = try MonitorCore.validateConfig(
            json: """
            {
              "enabled": true,
              "pollIntervalSeconds": 1,
              "sshTimeoutSeconds": 999,
              "historyPoints": 9000,
              "topProcessCount": 99,
              "hosts": [
                {"id": "workstation", "name": "Workstation", "sshAlias": "workstation-alias"},
                {"id": "tailnet", "sshAlias": "user@host.tailnet.ts.net", "remoteCommand": "/usr/bin/keyriven-monitor"}
              ],
              "alerts": {
                "overheating": {"enabled": true, "temperatureC": 999},
                "memory": {"enabled": true, "usedPercent": 1},
                "disconnect": {"enabled": true}
              }
            }
            """
        )
        XCTAssertTrue(config.enabled)
        XCTAssertEqual(config.pollIntervalSeconds, 5)
        XCTAssertEqual(config.sshTimeoutSeconds, 30)
        XCTAssertEqual(config.historyPoints, 240)
        XCTAssertEqual(config.topProcessCount, 10)
        XCTAssertEqual(config.hosts.count, 2)
        XCTAssertEqual(config.hosts[0].remoteCommand, "keyriven-monitor")
        XCTAssertEqual(config.hosts[1].name, "user@host.tailnet.ts.net")
        XCTAssertEqual(config.hosts[1].remoteCommand, "/usr/bin/keyriven-monitor")
        XCTAssertEqual(config.alerts.overheating.temperatureC, 110)
        XCTAssertEqual(config.alerts.memory.usedPercent, 50)

        for invalid in [
            "[]",
            "{bad",
            #"{"hosts":[{"id":"box","sshAlias":"box;id"}]}"#,
            #"{"hosts":[{"id":"box","sshAlias":"box host"}]}"#,
            #"{"hosts":[{"id":"box","sshAlias":"-oProxyCommand=sh"}]}"#,
            #"{"hosts":[{"id":"box","sshAlias":"box","remoteCommand":"keyriven-monitor --json"}]}"#,
            #"{"hosts":[{"id":"dup","sshAlias":"one"},{"id":"dup","sshAlias":"two"}]}"#,
        ] {
            XCTAssertThrowsError(try MonitorCore.validateConfig(json: invalid), invalid) { error in
                guard case MonitorCoreError.invalidInput(let message) = error else {
                    return XCTFail("unexpected error: \(error)")
                }
                XCTAssertFalse(message.isEmpty)
            }
        }
        XCTAssertThrowsError(try MonitorCore.validateConfig(json: #"{"hosts":[{"id":"box","sshAlias":"box;id"}]}"#)) { error in
            XCTAssertTrue(error.localizedDescription.contains("sshAlias"))
        }
    }

    func testSnapshotFixturesParseAndMissingSensorsStayOptional() throws {
        let full = try MonitorTestFixtures.snapshot("snapshot_full.json")
        XCTAssertEqual(full.schemaVersion, 1)
        XCTAssertEqual(full.host.hostname, "demo-workstation")
        XCTAssertEqual(full.host.uptimeSeconds, 93_784)
        XCTAssertEqual(full.cpu.cores, 4)
        XCTAssertEqual(full.cpu.temperatureC, 54)
        XCTAssertEqual(full.memory?.usedPercent, 37.5)
        XCTAssertEqual(full.battery?.capacityPercent, 82)
        XCTAssertEqual(full.battery?.cycleCount, 123)
        XCTAssertEqual(full.battery?.charging, true)
        XCTAssertEqual(full.battery?.status, "Charging")
        XCTAssertEqual(full.disk?.mount, "/")
        XCTAssertEqual(full.network?.interfaces, ["eth0", "tailscale0"])
        XCTAssertEqual(full.processes.map(\.pid), [101, 204, 307])
        XCTAssertEqual(full.processes[1].name, "worker (pool 2)")

        let missing = try MonitorTestFixtures.snapshot("snapshot_missing.json")
        XCTAssertEqual(missing.host.hostname, "minimal-host")
        XCTAssertNil(missing.host.uptimeSeconds)
        XCTAssertNil(missing.cpu.temperatureC)
        XCTAssertNil(missing.memory)
        XCTAssertNil(missing.swap)
        XCTAssertNil(missing.disk)
        XCTAssertNil(missing.battery)
        XCTAssertNil(missing.network)
        XCTAssertTrue(missing.processes.isEmpty)
        XCTAssertTrue(missing.missing.contains("battery"))
        XCTAssertTrue(missing.missing.contains("cpu.temperatureC"))

        XCTAssertThrowsError(try MonitorCore.parseSnapshot(json: #"{"schemaVersion":2}"#)) { error in
            XCTAssertTrue(error.localizedDescription.contains("schemaVersion"))
        }
        XCTAssertThrowsError(try MonitorCore.parseSnapshot(json: "not json"))
        XCTAssertThrowsError(try MonitorCore.parseSnapshot(json: "[]"))
        let oversized = "{\"schemaVersion\":1,\"missing\":[\"" + String(repeating: "a", count: 270_000) + "\"]}"
        XCTAssertThrowsError(try MonitorCore.parseSnapshot(json: oversized)) { error in
            XCTAssertTrue(error.localizedDescription.contains("exceeds"))
        }
    }

    func testAlertsAreOptInAndEvaluateThroughSharedCore() throws {
        let full = try MonitorTestFixtures.snapshot("snapshot_full.json")
        let hot = try MonitorTestFixtures.snapshot("snapshot_alert.json")
        let disabled = MonitorAlertSettings()

        let quiet = try MonitorCore.evaluateAlerts(
            alerts: disabled,
            hostId: "workstation",
            hostName: "Workstation",
            reachable: true,
            snapshot: hot,
            previousActive: []
        )
        XCTAssertTrue(quiet.active.isEmpty)
        XCTAssertTrue(quiet.raised.isEmpty)
        XCTAssertTrue(quiet.cleared.isEmpty)

        var alerts = MonitorAlertSettings()
        alerts.overheating = TemperatureAlertSettings(enabled: true, temperatureC: 85)
        alerts.memory = MemoryAlertSettings(enabled: true, usedPercent: 90)
        alerts.disconnect = DisconnectAlertSettings(enabled: true)

        let raised = try MonitorCore.evaluateAlerts(
            alerts: alerts,
            hostId: "workstation",
            hostName: "Workstation",
            reachable: true,
            snapshot: hot,
            previousActive: []
        )
        XCTAssertEqual(raised.active.map(\.kind), ["overheating", "memory"])
        XCTAssertEqual(raised.raised.count, 2)
        XCTAssertTrue(raised.cleared.isEmpty)
        XCTAssertEqual(raised.active[0].title, "Workstation is overheating")
        XCTAssertTrue(raised.active[0].detail.contains("92.0 °C"))
        XCTAssertEqual(raised.active[1].title, "Workstation is low on memory")
        XCTAssertEqual(raised.active[1].severity, "warning")

        let cleared = try MonitorCore.evaluateAlerts(
            alerts: alerts,
            hostId: "workstation",
            hostName: "Workstation",
            reachable: true,
            snapshot: full,
            previousActive: ["overheating", "memory"]
        )
        XCTAssertTrue(cleared.active.isEmpty)
        XCTAssertEqual(cleared.cleared, ["overheating", "memory"])

        let offline = try MonitorCore.evaluateAlerts(
            alerts: alerts,
            hostId: "workstation",
            hostName: "Workstation",
            reachable: false,
            snapshot: nil,
            previousActive: ["overheating", "memory"]
        )
        XCTAssertEqual(offline.active.map(\.kind), ["disconnect"])
        XCTAssertEqual(offline.raised.map(\.kind), ["disconnect"])
        XCTAssertEqual(offline.cleared, ["overheating", "memory"])
        XCTAssertEqual(offline.active[0].severity, "critical")

        let recovered = try MonitorCore.evaluateAlerts(
            alerts: alerts,
            hostId: "workstation",
            hostName: "Workstation",
            reachable: true,
            snapshot: full,
            previousActive: ["disconnect"]
        )
        XCTAssertTrue(recovered.active.isEmpty)
        XCTAssertEqual(recovered.cleared, ["disconnect"])
    }

    func testConfigLocationDefaultAndEnvironmentOverride() {
        let home = URL(fileURLWithPath: "/tmp/keyriven-demo-home", isDirectory: true)
        let defaultURL = MonitorConfigLocation.defaultURL(environment: [:], home: home)
        XCTAssertEqual(
            defaultURL.path,
            "/tmp/keyriven-demo-home/Library/Application Support/Keyriven/monitor.json"
        )
        let absolute = MonitorConfigLocation.defaultURL(
            environment: ["KEYRIVEN_MONITOR_CONFIG": "/tmp/custom-monitor.json"],
            home: home
        )
        XCTAssertEqual(absolute.path, "/tmp/custom-monitor.json")
        let tilde = MonitorConfigLocation.defaultURL(
            environment: ["KEYRIVEN_MONITOR_CONFIG": "~/configs/monitor.json"],
            home: home
        )
        XCTAssertEqual(tilde.path, "/tmp/keyriven-demo-home/configs/monitor.json")
        let emptyOverride = MonitorConfigLocation.defaultURL(
            environment: ["KEYRIVEN_MONITOR_CONFIG": "   "],
            home: home
        )
        XCTAssertEqual(emptyOverride, defaultURL)
    }
}
