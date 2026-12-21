import Foundation
import XCTest
@testable import KeyrivenMonitorKit

final class MonitorEngineTests: XCTestCase {
    private let queue = DispatchQueue(label: "keyriven.monitor.engine.tests")

    private func host(
        _ id: String,
        name: String? = nil,
        alias: String? = nil,
        command: String = "keyriven-monitor"
    ) -> MonitorHostConfig {
        MonitorHostConfig(
            id: id,
            name: name ?? id.capitalized,
            sshAlias: alias ?? "\(id)-alias",
            remoteCommand: command
        )
    }

    private func fullData() throws -> Data {
        try MonitorTestFixtures.data("snapshot_full.json")
    }

    private func alertData() throws -> Data {
        try MonitorTestFixtures.data("snapshot_alert.json")
    }

    func testDisabledAndInvalidConfigNeverPoll() {
        let transport = MockTransport()
        let manual = ManualScheduler()
        let disabled = MonitorEngine(
            config: MonitorConfig(hosts: [host("alpha")]),
            transport: transport,
            callbackQueue: queue,
            scheduler: manual.scheduler
        )
        queue.sync {
            disabled.start()
            disabled.refreshNow()
        }
        XCTAssertFalse(queue.sync { disabled.isEnabled })
        XCTAssertFalse(queue.sync { disabled.isRunning })
        Thread.sleep(forTimeInterval: 0.05)
        XCTAssertTrue(transport.requests.isEmpty)
        XCTAssertTrue(manual.entries.isEmpty)

        let invalidTransport = MockTransport()
        let invalid = MonitorEngine(
            config: MonitorConfig(enabled: true, hosts: [host("alpha")]),
            configError: "bad config",
            transport: invalidTransport,
            callbackQueue: queue,
            scheduler: ManualScheduler().scheduler
        )
        queue.sync { invalid.start() }
        Thread.sleep(forTimeInterval: 0.05)
        XCTAssertTrue(invalidTransport.requests.isEmpty)
        XCTAssertFalse(queue.sync { invalid.isEnabled })
    }

    func testPollingTimesOutAndIndependentHostsKeepBoundedHistory() throws {
        let full = try fullData()
        let alert = try alertData()
        let transport = MockTransport()
        let manual = ManualScheduler()
        let config = MonitorConfig(
            enabled: true,
            pollIntervalSeconds: 10,
            sshTimeoutSeconds: 7,
            historyPoints: 3,
            hosts: [host("alpha", name: "Alpha"), host("beta", name: "Beta")]
        )
        let engine = MonitorEngine(
            config: config,
            transport: transport,
            callbackQueue: queue,
            scheduler: manual.scheduler
        )
        queue.sync { engine.start() }
        XCTAssertEqual(transport.requests.count, 2)
        XCTAssertEqual(Set(transport.requests.map { $0.host.id }), ["alpha", "beta"])
        XCTAssertEqual(transport.requests.map { $0.timeoutSeconds }, [7, 7])
        XCTAssertTrue(manual.entries.isEmpty)

        // Finish beta first: alpha remains in flight and untouched.
        let betaIndex = try XCTUnwrap(transport.requestIndex(for: "beta"))
        transport.complete(betaIndex, with: .success(alert))
        XCTAssertTrue(waitUntil { self.queue.sync { engine.state(for: "beta")?.connectivity == .online } })
        XCTAssertEqual(manual.activeDelays, [10])
        queue.sync {
            XCTAssertEqual(engine.state(for: "alpha")?.isPolling, true)
            XCTAssertEqual(engine.state(for: "alpha")?.connectivity, MonitorConnectivity.unknown)
            XCTAssertNil(engine.state(for: "alpha")?.snapshot)
        }

        let alphaIndex = try XCTUnwrap(transport.requestIndex(for: "alpha"))
        transport.complete(alphaIndex, with: .success(full))
        XCTAssertTrue(waitUntil { self.queue.sync { engine.state(for: "alpha")?.connectivity == .online } })
        XCTAssertEqual(manual.activeDelays, [10, 10])
        queue.sync {
            XCTAssertEqual(engine.state(for: "alpha")?.snapshot?.host.hostname, "demo-workstation")
            XCTAssertEqual(engine.state(for: "beta")?.snapshot?.cpu.usagePercent, 75.5)
            XCTAssertEqual(engine.state(for: "alpha")?.history.samples.count, 1)
            XCTAssertEqual(engine.state(for: "beta")?.history.samples.count, 1)
        }

        // Four more polls keep three samples per host, newest last.
        for round in 0..<4 {
            let before = transport.requests.count
            queue.sync { engine.refreshNow() }
            XCTAssertTrue(waitUntil { transport.requests.count == before + 2 })
            for index in before..<(before + 2) {
                let hostId = transport.requests[index].host.id
                let payload = hostId == "alpha" && round % 2 == 0 ? alert : full
                transport.complete(index, with: .success(payload))
            }
            XCTAssertTrue(waitUntil {
                self.queue.sync {
                    engine.state(for: "alpha")?.isPolling == false
                        && engine.state(for: "beta")?.isPolling == false
                }
            })
            XCTAssertEqual(manual.activeDelays.count, 2)
        }
        queue.sync {
            let alpha = engine.state(for: "alpha")
            let beta = engine.state(for: "beta")
            XCTAssertEqual(alpha?.history.samples.count, 3)
            XCTAssertEqual(beta?.history.samples.count, 3)
            XCTAssertEqual(alpha?.history.samples.last?.cpuPercent, 0.0) // round 3 used full
            XCTAssertEqual(beta?.history.samples.last?.memoryPercent, 37.5)
            XCTAssertEqual(alpha?.history.samples.last?.temperatureC, 54.0)
            XCTAssertTrue(alpha?.activeAlerts.isEmpty ?? false)
            XCTAssertTrue(beta?.activeAlerts.isEmpty ?? false)
        }
    }

    func testFailureBackoffAndManualRefreshResetsSchedule() throws {
        let full = try fullData()
        let transport = MockTransport()
        let manual = ManualScheduler()
        let config = MonitorConfig(
            enabled: true,
            pollIntervalSeconds: 10,
            sshTimeoutSeconds: 8,
            hosts: [host("alpha")]
        )
        let engine = MonitorEngine(
            config: config,
            transport: transport,
            callbackQueue: queue,
            scheduler: manual.scheduler
        )
        queue.sync { engine.start() }
        XCTAssertEqual(transport.requests.count, 1)
        XCTAssertEqual(transport.requests[0].timeoutSeconds, 8)

        transport.complete(
            0,
            with: .failure(.exited(code: 255, stderr: "Permission denied (publickey)."))
        )
        XCTAssertTrue(waitUntil { self.queue.sync { engine.state(for: "alpha")?.connectivity == .offline } })
        queue.sync {
            let state = engine.state(for: "alpha")
            XCTAssertEqual(state?.failureCount, 1)
            XCTAssertTrue(state?.lastError?.contains("Permission denied") == true)
            XCTAssertNil(state?.history.samples.first)
        }
        XCTAssertEqual(manual.activeDelays, [10])

        let firstTimer = try XCTUnwrap(manual.activeIndices.first)
        manual.fire(firstTimer)
        XCTAssertTrue(waitUntil { transport.requests.count == 2 })
        transport.complete(1, with: .failure(.timedOut(8)))
        XCTAssertTrue(waitUntil { self.queue.sync { engine.state(for: "alpha")?.failureCount == 2 } })
        XCTAssertEqual(manual.activeDelays, [20])

        let secondTimer = try XCTUnwrap(manual.activeIndices.first)
        manual.fire(secondTimer)
        XCTAssertTrue(waitUntil { transport.requests.count == 3 })
        transport.complete(2, with: .failure(.exited(code: 255, stderr: "Connection refused")))
        XCTAssertTrue(waitUntil { self.queue.sync { engine.state(for: "alpha")?.failureCount == 3 } })
        XCTAssertEqual(manual.activeDelays, [40])

        // Manual refresh cancels the pending 40 s timer and polls immediately.
        queue.sync { engine.refreshNow() }
        XCTAssertTrue(waitUntil { transport.requests.count == 4 })
        XCTAssertTrue(manual.activeIndices.isEmpty)
        XCTAssertEqual(transport.requests[3].timeoutSeconds, 8)

        transport.complete(3, with: .success(full))
        XCTAssertTrue(waitUntil { self.queue.sync { engine.state(for: "alpha")?.connectivity == .online } })
        queue.sync {
            let state = engine.state(for: "alpha")
            XCTAssertEqual(state?.failureCount, 0)
            XCTAssertNil(state?.lastError)
            XCTAssertEqual(state?.history.samples.count, 1)
            XCTAssertEqual(state?.snapshot?.battery?.cycleCount, 123)
        }
        XCTAssertEqual(manual.activeDelays, [10])
    }

    func testNoOverlappingPollsPerHostAndRefreshCancelsTimer() throws {
        let full = try fullData()
        let transport = MockTransport()
        let manual = ManualScheduler()
        let engine = MonitorEngine(
            config: MonitorConfig(enabled: true, pollIntervalSeconds: 10, hosts: [host("alpha")]),
            transport: transport,
            callbackQueue: queue,
            scheduler: manual.scheduler
        )
        queue.sync { engine.start() }
        XCTAssertEqual(transport.requests.count, 1)
        queue.sync { engine.refreshNow() }
        Thread.sleep(forTimeInterval: 0.05)
        XCTAssertEqual(transport.requests.count, 1)

        transport.complete(0, with: .success(full))
        XCTAssertTrue(waitUntil { self.queue.sync { engine.state(for: "alpha")?.connectivity == .online } })
        XCTAssertEqual(manual.activeIndices.count, 1)
        let firstTimer = try XCTUnwrap(manual.entries.first)
        XCTAssertFalse(firstTimer.task.isCancelled)

        queue.sync { engine.refreshNow() }
        XCTAssertTrue(firstTimer.task.isCancelled)
        XCTAssertTrue(manual.activeIndices.isEmpty)
        XCTAssertTrue(waitUntil { transport.requests.count == 2 })
        transport.complete(1, with: .success(full))
        XCTAssertTrue(waitUntil { self.queue.sync { engine.state(for: "alpha")?.history.samples.count == 2 } })
    }

    func testInvalidMetricsOutputIsTreatedAsFailure() throws {
        let transport = MockTransport()
        let manual = ManualScheduler()
        let engine = MonitorEngine(
            config: MonitorConfig(enabled: true, pollIntervalSeconds: 10, hosts: [host("alpha")]),
            transport: transport,
            callbackQueue: queue,
            scheduler: manual.scheduler
        )
        queue.sync { engine.start() }
        transport.complete(0, with: .success(Data("not json".utf8)))
        XCTAssertTrue(waitUntil { self.queue.sync { engine.state(for: "alpha")?.connectivity == .offline } })
        queue.sync {
            let state = engine.state(for: "alpha")
            XCTAssertEqual(state?.failureCount, 1)
            XCTAssertTrue(state?.lastError?.contains("Invalid metrics output") == true)
            XCTAssertNil(state?.snapshot)
            XCTAssertEqual(state?.history.samples.count, 0)
        }
        XCTAssertEqual(manual.activeDelays, [10])

        queue.sync { engine.refreshNow() }
        XCTAssertTrue(waitUntil { transport.requests.count == 2 })
        transport.complete(1, with: .success(Data(#"{"schemaVersion":9}"#.utf8)))
        XCTAssertTrue(waitUntil { self.queue.sync { engine.state(for: "alpha")?.failureCount == 2 } })
        queue.sync {
            XCTAssertTrue(engine.state(for: "alpha")?.lastError?.contains("schemaVersion") == true)
            XCTAssertEqual(engine.state(for: "alpha")?.history.samples.count, 0)
        }
    }

    func testAlertsRaiseAndClearOnlyWhenOptedIn() throws {
        let full = try fullData()
        let hot = try alertData()

        // Default (alerts disabled): hot data and disconnects stay quiet.
        let quietTransport = MockTransport()
        let quietScheduler = ManualScheduler()
        let quiet = MonitorEngine(
            config: MonitorConfig(enabled: true, pollIntervalSeconds: 10, hosts: [host("alpha", name: "Alpha")]),
            transport: quietTransport,
            callbackQueue: queue,
            scheduler: quietScheduler.scheduler
        )
        var quietEvents = 0
        queue.sync {
            quiet.onAlertRaised = { _, _ in quietEvents += 1 }
            quiet.start()
        }
        quietTransport.complete(0, with: .success(hot))
        XCTAssertTrue(waitUntil { self.queue.sync { quiet.state(for: "alpha")?.connectivity == .online } })
        queue.sync { quiet.refreshNow() }
        XCTAssertTrue(waitUntil { quietTransport.requests.count == 2 })
        quietTransport.complete(1, with: .failure(.timedOut(8)))
        XCTAssertTrue(waitUntil { self.queue.sync { quiet.state(for: "alpha")?.connectivity == .offline } })
        queue.sync {
            XCTAssertTrue(quiet.state(for: "alpha")?.activeAlerts.isEmpty ?? false)
            XCTAssertEqual(quietEvents, 0)
        }

        // Opt-in: all three alert kinds enabled.
        var alerts = MonitorAlertSettings()
        alerts.overheating = TemperatureAlertSettings(enabled: true, temperatureC: 85)
        alerts.memory = MemoryAlertSettings(enabled: true, usedPercent: 90)
        alerts.disconnect = DisconnectAlertSettings(enabled: true)
        let transport = MockTransport()
        let manual = ManualScheduler()
        let engine = MonitorEngine(
            config: MonitorConfig(
                enabled: true,
                pollIntervalSeconds: 10,
                hosts: [host("alpha", name: "Alpha")],
                alerts: alerts
            ),
            transport: transport,
            callbackQueue: queue,
            scheduler: manual.scheduler
        )
        var raised: [String] = []
        var cleared: [String] = []
        var raisedHosts: [String] = []
        queue.sync {
            engine.onAlertRaised = { alert, host in
                raised.append(alert.kind)
                raisedHosts.append(host.id)
            }
            engine.onAlertCleared = { kind, _ in cleared.append(kind) }
            engine.start()
        }

        transport.complete(0, with: .success(hot))
        XCTAssertTrue(waitUntil { self.queue.sync { engine.state(for: "alpha")?.activeAlerts.count == 2 } })
        queue.sync {
            let state = engine.state(for: "alpha")
            XCTAssertEqual(state?.activeAlerts.map { $0.kind }, ["overheating", "memory"])
            XCTAssertEqual(state?.activeAlerts.first?.title, "Alpha is overheating")
            XCTAssertEqual(raised, ["overheating", "memory"])
            XCTAssertEqual(raisedHosts, ["alpha", "alpha"])
            XCTAssertTrue(cleared.isEmpty)
        }

        queue.sync { engine.refreshNow() }
        XCTAssertTrue(waitUntil { transport.requests.count == 2 })
        transport.complete(1, with: .success(full))
        XCTAssertTrue(waitUntil { self.queue.sync { engine.state(for: "alpha")?.activeAlerts.isEmpty == true } })
        queue.sync {
            XCTAssertEqual(cleared, ["overheating", "memory"])
            XCTAssertEqual(raised, ["overheating", "memory"])
        }

        queue.sync { engine.refreshNow() }
        XCTAssertTrue(waitUntil { transport.requests.count == 3 })
        transport.complete(2, with: .failure(.exited(code: 255, stderr: "Connection refused")))
        XCTAssertTrue(waitUntil { self.queue.sync { engine.state(for: "alpha")?.activeAlerts.count == 1 } })
        queue.sync {
            let state = engine.state(for: "alpha")
            XCTAssertEqual(state?.activeAlerts.map { $0.kind }, ["disconnect"])
            XCTAssertEqual(state?.activeAlerts.first?.severity, "critical")
            XCTAssertEqual(raised, ["overheating", "memory", "disconnect"])
        }

        queue.sync { engine.refreshNow() }
        XCTAssertTrue(waitUntil { transport.requests.count == 4 })
        transport.complete(3, with: .success(full))
        XCTAssertTrue(waitUntil { self.queue.sync { engine.state(for: "alpha")?.activeAlerts.isEmpty == true } })
        queue.sync {
            XCTAssertEqual(cleared, ["overheating", "memory", "disconnect"])
            XCTAssertEqual(raised, ["overheating", "memory", "disconnect"])
        }
    }

    func testUpdateConfigPreservesMatchingHostStateAndDisableStops() throws {
        let full = try fullData()
        let transport = MockTransport()
        let manual = ManualScheduler()
        let originalHost = host("alpha", name: "Alpha", alias: "alpha-alias")
        let engine = MonitorEngine(
            config: MonitorConfig(enabled: true, pollIntervalSeconds: 10, hosts: [originalHost]),
            transport: transport,
            callbackQueue: queue,
            scheduler: manual.scheduler
        )
        queue.sync { engine.start() }
        transport.complete(0, with: .success(full))
        XCTAssertTrue(waitUntil { self.queue.sync { engine.state(for: "alpha")?.connectivity == .online } })
        queue.sync {
            XCTAssertEqual(engine.state(for: "alpha")?.history.samples.count, 1)
            XCTAssertEqual(manual.activeDelays, [10])
        }

        // Same alias + command, renamed and faster interval: state survives and
        // polling restarts automatically because the engine was running.
        let renamed = host("alpha", name: "Alpha Renamed", alias: "alpha-alias")
        queue.sync {
            engine.updateConfig(
                MonitorConfig(enabled: true, pollIntervalSeconds: 20, historyPoints: 2, hosts: [renamed])
            )
        }
        XCTAssertTrue(waitUntil { transport.requests.count == 2 })
        queue.sync {
            let state = engine.state(for: "alpha")
            XCTAssertEqual(state?.config.name, "Alpha Renamed")
            XCTAssertEqual(state?.history.capacity, 2)
            XCTAssertEqual(state?.history.samples.count, 1)
            XCTAssertNotNil(state?.snapshot)
            XCTAssertEqual(state?.connectivity, .online)
            XCTAssertEqual(state?.isPolling, true)
            XCTAssertTrue(manual.activeIndices.isEmpty)
        }

        // Changing the SSH alias resets host state (no stale metrics/history).
        let moved = host("alpha", name: "Alpha Renamed", alias: "alpha-new-alias")
        queue.sync {
            engine.updateConfig(
                MonitorConfig(enabled: true, pollIntervalSeconds: 20, hosts: [moved])
            )
        }
        XCTAssertTrue(waitUntil { transport.requests.count == 3 })
        queue.sync {
            let state = engine.state(for: "alpha")
            XCTAssertEqual(state?.config.sshAlias, "alpha-new-alias")
            XCTAssertNil(state?.snapshot)
            XCTAssertEqual(state?.history.samples.count, 0)
            XCTAssertEqual(state?.connectivity, MonitorConnectivity.unknown)
        }

        // Disabling stops in-flight work and cancels transport tasks.
        queue.sync {
            engine.updateConfig(
                MonitorConfig(enabled: false, pollIntervalSeconds: 20, hosts: [moved])
            )
        }
        queue.sync {
            XCTAssertFalse(engine.isRunning)
            XCTAssertFalse(engine.isEnabled)
            XCTAssertTrue(manual.activeIndices.isEmpty)
            XCTAssertEqual(transport.tasks.last?.isCancelled, true)
            engine.refreshNow()
        }
        Thread.sleep(forTimeInterval: 0.05)
        XCTAssertEqual(transport.requests.count, 3)
        // Late completion after disable is ignored.
        transport.complete(2, with: .success(full))
        Thread.sleep(forTimeInterval: 0.05)
        queue.sync {
            XCTAssertNil(engine.state(for: "alpha")?.snapshot)
            XCTAssertEqual(engine.state(for: "alpha")?.history.samples.count, 0)
        }
    }

    func testStopCancelsInFlightAndIgnoresStaleCompletionsAndTimers() throws {
        let full = try fullData()
        let transport = MockTransport()
        let manual = ManualScheduler()
        let engine = MonitorEngine(
            config: MonitorConfig(enabled: true, pollIntervalSeconds: 10, hosts: [host("alpha")]),
            transport: transport,
            callbackQueue: queue,
            scheduler: manual.scheduler
        )
        queue.sync { engine.start() }
        XCTAssertEqual(transport.requests.count, 1)
        XCTAssertEqual(transport.tasks.first?.isCancelled, false)
        queue.sync { engine.stop() }
        queue.sync {
            XCTAssertFalse(engine.isRunning)
            XCTAssertEqual(transport.tasks.first?.isCancelled, true)
            XCTAssertEqual(engine.state(for: "alpha")?.isPolling, false)
        }
        transport.complete(0, with: .success(full))
        Thread.sleep(forTimeInterval: 0.05)
        queue.sync {
            XCTAssertEqual(engine.state(for: "alpha")?.connectivity, MonitorConnectivity.unknown)
            XCTAssertNil(engine.state(for: "alpha")?.snapshot)
        }

        // Restart, finish a poll, then stop before the timer fires.
        queue.sync { engine.start() }
        XCTAssertTrue(waitUntil { transport.requests.count == 2 })
        transport.complete(1, with: .success(full))
        XCTAssertTrue(waitUntil { self.queue.sync { engine.state(for: "alpha")?.connectivity == .online } })
        XCTAssertEqual(manual.activeIndices.count, 1)
        let timerIndex = try XCTUnwrap(manual.activeIndices.first)
        queue.sync { engine.stop() }
        XCTAssertTrue(manual.entries[timerIndex].task.isCancelled)
        // Even if a cancelled timer callback leaks through, generation blocks it.
        manual.fire(timerIndex)
        Thread.sleep(forTimeInterval: 0.05)
        XCTAssertEqual(transport.requests.count, 2)
    }

    func testBackoffDelayFormula() {
        XCTAssertEqual(MonitorEngine.backoffDelay(baseInterval: 10, failureCount: 1), 10)
        XCTAssertEqual(MonitorEngine.backoffDelay(baseInterval: 10, failureCount: 2), 20)
        XCTAssertEqual(MonitorEngine.backoffDelay(baseInterval: 10, failureCount: 3), 40)
        XCTAssertEqual(MonitorEngine.backoffDelay(baseInterval: 10, failureCount: 4), 80)
        XCTAssertEqual(MonitorEngine.backoffDelay(baseInterval: 10, failureCount: 5), 120)
        XCTAssertEqual(MonitorEngine.backoffDelay(baseInterval: 10, failureCount: 50), 120)
        XCTAssertEqual(MonitorEngine.backoffDelay(baseInterval: 15, failureCount: 0), 15)
        XCTAssertEqual(MonitorEngine.backoffDelay(baseInterval: 15, failureCount: 3), 60)
        // Never poll faster than the configured base interval, even if the cap
        // is lower than a long base interval.
        XCTAssertEqual(MonitorEngine.backoffDelay(baseInterval: 300, failureCount: 3), 300)
    }
}
