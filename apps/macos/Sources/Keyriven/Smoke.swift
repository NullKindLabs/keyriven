import Foundation
import KeyrivenBridge
import KeyrivenMonitorKit

private struct SmokeCheck: Codable {
    let name: String
    let ok: Bool
    let detail: String
}

private struct SmokeReport: Codable {
    let ok: Bool
    let platform: String
    let version: String
    let bundleIdentifier: String
    let appCount: Int
    let checks: [SmokeCheck]
}

/// Headless packaged-app smoke checks. Exercises the actual bundled Rust static
/// library through `KeyrivenBridge`, native application discovery and cache
/// round-tripping without opening a window. Exit code 0 means every check
/// passed; report JSON is printed and optionally written to `--smoke-report`.
public enum Smoke {
    private static let expectedBundleIdentifier = "io.github.prakhar-1005.keyriven.macos"

    /// Synthetic snapshot used by headless smoke checks (no real host data).
    private static let sampleSnapshotJSON = """
    {"schemaVersion":1,"collectedAt":1760000000,"host":{"hostname":"smoke-host","kernel":"6.8.0-smoke","os":"Demo Linux","uptimeSeconds":3600},"cpu":{"usagePercent":42.5,"load1":0.5,"load5":0.4,"load15":0.3,"cores":4,"temperatureC":92.0},"memory":{"totalBytes":8589934592,"usedBytes":8160437862,"availableBytes":429496730,"usedPercent":95.0},"battery":{"present":true,"capacityPercent":80,"status":"Discharging","charging":false,"healthPercent":90,"energyFullWh":45.0,"energyDesignWh":50.0,"cycleCount":42},"processes":[{"pid":123,"name":"demo-proc","cpuPercent":12.5,"memoryPercent":4.0,"rssBytes":343597384}],"missing":["swap","disk","network"]}
    """

    public static func run(arguments: [String]) -> Int32 {
        var checks: [SmokeCheck] = []
        func check(_ name: String, _ condition: Bool, _ detail: String) {
            checks.append(SmokeCheck(name: name, ok: condition, detail: detail))
        }

        let bundleIdentifier = Bundle.main.bundleIdentifier ?? ""
        check(
            "bundle_identifier",
            bundleIdentifier == expectedBundleIdentifier,
            bundleIdentifier.isEmpty ? "missing bundle identifier" : bundleIdentifier
        )

        let coreVersion = KeyrivenCore.version
        check(
            "core_version",
            coreVersion.contains("keyriven-core") && coreVersion.contains("jsonl-protocol-1"),
            coreVersion
        )

        let fileManager = FileManager.default
        let tempDirectory = fileManager.temporaryDirectory.appendingPathComponent(
            "keyriven-macos-smoke-\(ProcessInfo.processInfo.processIdentifier)-\(UUID().uuidString)",
            isDirectory: true
        )
        var appCount = 0
        do {
            try fileManager.createDirectory(at: tempDirectory, withIntermediateDirectories: true)
            defer { try? fileManager.removeItem(at: tempDirectory) }

            let core = try KeyrivenCore(usagePath: tempDirectory.appendingPathComponent("usage.json").path)
            let syntheticApps = [
                CoreApp(
                    id: "calc",
                    name: "Calculator",
                    subtitle: "Application",
                    keywords: ["math"],
                    iconRef: "/System/Applications/Calculator.app",
                    launchTarget: "/System/Applications/Calculator.app"
                ),
                CoreApp(
                    id: "notes",
                    name: "Notes",
                    subtitle: "Application",
                    keywords: ["memo"],
                    iconRef: "/System/Applications/Notes.app",
                    launchTarget: "/System/Applications/Notes.app"
                ),
                CoreApp(
                    id: NativeApp.monitorCommandID,
                    name: "Keyriven Monitor",
                    subtitle: "Command · Remote host dashboard",
                    keywords: ["monitor"],
                    iconRef: NativeApp.monitorCommandIconRef,
                    launchTarget: ""
                ),
            ]
            try core.setCatalog(syntheticApps)

            let calc = try core.search(query: "= 6*7", files: [], filesReady: true, now: 1_760_000_000)
            check(
                "core_calculator",
                calc.results.first?.title == "42" && calc.results.first?.resultAction == .copy,
                calc.results.first?.title ?? "no result"
            )

            let blocked = try core.search(
                query: "> echo should-not-run",
                files: [],
                filesReady: true,
                now: 1_760_000_000
            )
            check(
                "core_shell_blocked",
                blocked.mode == "hint" && blocked.fileQuery == nil
                    && blocked.results.allSatisfy { !$0.actionable },
                blocked.results.first?.title ?? "no result"
            )

            let aiRouting = try core.search(
                query: "? what is 2+2",
                files: [],
                filesReady: true,
                now: 1_760_000_000
            )
            let aiRow = aiRouting.results.first
            let aiBare = try core.search(
                query: "?",
                files: [],
                filesReady: true,
                now: 1_760_000_000
            )
            check(
                "core_ai_routing",
                aiRouting.mode == "ai" && aiRouting.fileQuery == nil
                    && aiRow?.resultKind == CoreResultKind.ai
                    && aiRow?.resultAction == CoreAction.askAi
                    && aiRow?.actionable == true && aiRow?.value == "what is 2+2"
                    && aiBare.mode == "hint"
                    && aiBare.results.allSatisfy { !$0.actionable },
                aiRow?.title ?? "no result"
            )

            let aiDefaults = try KeyrivenAi.defaults()
            let aiPrepared = try KeyrivenAi.prepare(
                query: "? what is 2+2?",
                baseUrl: aiDefaults.baseUrl,
                model: aiDefaults.model
            )
            let aiAnswer = try KeyrivenAi.parseResponse(
                #"{"choices":[{"message":{"role":"assistant","content":"  Mock answer: 4  "}}]}"#
            )
            check(
                "ai_prepare_parse_offline",
                aiPrepared.endpoint == aiDefaults.baseUrl + "/chat/completions"
                    && aiPrepared.bodyJson.contains(aiDefaults.model)
                    && aiPrepared.bodyJson.contains("what is 2+2?")
                    && aiAnswer == "Mock answer: 4",
                aiPrepared.endpoint
            )

            let ranked = try core.search(query: "calc", files: [], filesReady: true, now: 1_760_000_000)
            check(
                "core_app_ranking",
                ranked.results.first?.title == "Calculator"
                    && ranked.results.first?.resultAction == .launchApp,
                ranked.results.first?.title ?? "no result"
            )

            let monitorSearch = try core.search(
                query: "key",
                files: [],
                filesReady: true,
                now: 1_760_000_000
            )
            let monitorResult = monitorSearch.results.first
            check(
                "core_monitor_command_result",
                monitorResult?.id == NativeApp.monitorCommandResultID
                    && monitorResult?.value == NativeApp.monitorCommandID
                    && monitorResult?.resultAction == .launchApp
                    && monitorResult?.isMonitorCommand == true,
                monitorResult?.id ?? "no result"
            )

            let emptyMonitorSearch = try core.search(
                query: "",
                files: [],
                filesReady: true,
                now: 1_760_000_000
            )
            check(
                "core_monitor_empty_query_second",
                emptyMonitorSearch.results.count >= 2
                    && emptyMonitorSearch.results[1].isMonitorCommand
                    && emptyMonitorSearch.results.filter(\.isMonitorCommand).count == 1,
                emptyMonitorSearch.results.map(\.title).joined(separator: ", ")
            )

            let pending = try core.search(query: "/report", files: [], filesReady: false, now: 1_760_000_000)
            check(
                "core_file_pending",
                pending.mode == "file_only" && pending.fileQuery == "report"
                    && pending.results.allSatisfy { !$0.actionable },
                pending.results.first?.title ?? "no result"
            )

            try core.setFiles([
                CoreFile(path: "/Users/demo/Documents/report.pdf", subtitle: "File · Documents"),
                CoreFile(path: "/Users/demo/Documents/notes.txt", subtitle: "File · Documents"),
            ])
            let fileResult = try core.search(
                query: "report",
                files: [],
                filesReady: true,
                useIndexedFiles: true,
                now: 1_760_000_000
            )
            check(
                "core_file_ranking",
                fileResult.results.first?.title == "report.pdf"
                    && fileResult.results.first?.resultAction == .openFile,
                fileResult.results.first?.title ?? "no result"
            )

            // Native app discovery and cache round-trip on the host Mac.
            let scanStarted = Date()
            let apps = AppCatalog.scan()
            appCount = apps.count
            let scanMilliseconds = Int(Date().timeIntervalSince(scanStarted) * 1000)
            check(
                "native_app_discovery",
                !apps.isEmpty,
                "discovered \(apps.count) apps in \(scanMilliseconds) ms"
            )
            try core.setCatalog(apps.map(\.coreApp))
            if let firstApp = apps.first {
                let appSearch = try core.search(
                    query: firstApp.name,
                    files: [],
                    filesReady: true,
                    now: 1_760_000_000
                )
                if let picked = appSearch.results.first(where: { $0.resultKind == .app }) {
                    check(
                        "native_app_ranking",
                        true,
                        "query '\(firstApp.name)' matched \(picked.title)"
                    )
                    let recorded = core.recordUse(for: picked, now: 1_760_000_000)
                    let frecent = try core.search(
                        query: "",
                        files: [],
                        filesReady: true,
                        now: 1_760_000_000
                    )
                    check(
                        "core_frecency_roundtrip",
                        recorded && frecent.results.first?.value == picked.value,
                        frecent.results.first?.title ?? "no result"
                    )
                } else {
                    check("native_app_ranking", false, "no app result for '\(firstApp.name)'")
                }
            }

            let cacheURL = tempDirectory.appendingPathComponent("apps-cache.json")
            let saved = AppCatalog.saveCache(apps, to: cacheURL)
            let loaded = AppCatalog.loadCache(from: cacheURL)
            check(
                "native_app_cache_roundtrip",
                saved && loaded == apps,
                "cached \(loaded?.count ?? 0) of \(apps.count) apps"
            )

            let defaultHotkey = HotkeyPlanner.defaults.first?.token ?? "none"
            let fallbackHotkey = HotkeyPlanner.defaults.dropFirst().first?.token ?? "none"
            check(
                "hotkey_default_control_space",
                defaultHotkey == "control+space"
                    && fallbackHotkey == "option+space"
                    && !HotkeyPlanner.defaults.contains { $0.token == "cmd+space" },
                "default=\(defaultHotkey) fallback=\(fallbackHotkey)"
            )

            let predicate = SpotlightSearch.predicate(for: ["report"])
            check(
                "spotlight_candidate_filter",
                predicate != nil
                    && SpotlightSearch.isVisibleCandidate("/Users/demo/Documents/report.pdf")
                    && !SpotlightSearch.isVisibleCandidate("/Users/demo/Library/report.pdf")
                    && !SpotlightSearch.isVisibleCandidate("/Users/demo/.hidden/report.pdf")
                    && !SpotlightSearch.isVisibleCandidate("/Applications/Calculator.app"),
                "visible-path filter and parameterized predicate"
            )

            let lockDirectory = tempDirectory.appendingPathComponent("instance-check", isDirectory: true)
            let firstInstance = SingleInstance(directory: lockDirectory)
            let secondInstance = SingleInstance(directory: lockDirectory)
            let firstAcquired = firstInstance.acquire()
            let secondRejected = firstAcquired && !secondInstance.acquire()
            firstInstance.markReady()
            let readyState = SingleInstance.waitForReadyState(in: lockDirectory, timeout: 0.5)
            firstInstance.release()
            let secondAcquired = secondInstance.acquire()
            secondInstance.release()
            check(
                "single_instance_lock_ready",
                firstAcquired && secondRejected && readyState && secondAcquired,
                "acquire=\(firstAcquired) rejectedSecond=\(secondRejected) ready=\(readyState) takeover=\(secondAcquired)"
            )
        } catch {
            check("core_session", false, String(describing: error))
        }

        do {
            let defaultConfig = try MonitorCore.validateConfig(json: "{}")
            check(
                "monitor_defaults_off",
                !defaultConfig.enabled && defaultConfig.hosts.isEmpty
                    && !defaultConfig.alerts.overheating.enabled
                    && !defaultConfig.alerts.memory.enabled
                    && !defaultConfig.alerts.disconnect.enabled,
                "enabled=\(defaultConfig.enabled) hosts=\(defaultConfig.hosts.count)"
            )
            var invalidHostRejected = false
            do {
                _ = try MonitorCore.validateConfig(
                    json: #"{"hosts":[{"id":"box","sshAlias":"bad host"}]}"#
                )
            } catch {
                invalidHostRejected = true
            }
            check("monitor_rejects_unsafe_host", invalidHostRejected, "sshAlias validation")

            let snapshot = try MonitorCore.parseSnapshot(json: sampleSnapshotJSON)
            check(
                "monitor_snapshot_validation",
                snapshot.schemaVersion == 1 && snapshot.host.hostname == "smoke-host"
                    && snapshot.battery?.cycleCount == 42 && snapshot.cpu.temperatureC == 92
                    && snapshot.processes.count == 1,
                snapshot.host.hostname
            )

            var alerts = MonitorAlertSettings()
            alerts.overheating = TemperatureAlertSettings(enabled: true, temperatureC: 85)
            alerts.memory = MemoryAlertSettings(enabled: true, usedPercent: 90)
            alerts.disconnect = DisconnectAlertSettings(enabled: true)
            let raised = try MonitorCore.evaluateAlerts(
                alerts: alerts,
                hostId: "smoke",
                hostName: "Smoke Host",
                reachable: true,
                snapshot: snapshot,
                previousActive: []
            )
            let offline = try MonitorCore.evaluateAlerts(
                alerts: alerts,
                hostId: "smoke",
                hostName: "Smoke Host",
                reachable: false,
                snapshot: nil,
                previousActive: ["overheating", "memory"]
            )
            check(
                "monitor_alert_evaluation",
                raised.active.map { $0.kind } == ["overheating", "memory"]
                    && raised.raised.count == 2
                    && offline.active.map { $0.kind } == ["disconnect"]
                    && offline.cleared == ["overheating", "memory"],
                "raised=\(raised.active.map { $0.kind }) offline=\(offline.active.map { $0.kind })"
            )

            let args = MonitorSSH.arguments(
                alias: "demo-host",
                remoteCommand: "keyriven-monitor",
                timeoutSeconds: 8
            )
            let joined = args.joined(separator: " ")
            check(
                "monitor_ssh_command",
                joined.contains("BatchMode=yes") && joined.contains("ConnectTimeout=8")
                    && !joined.contains("StrictHostKeyChecking")
                    && !joined.contains("UserKnownHostsFile")
                    && Array(args.suffix(2)) == ["demo-host", "keyriven-monitor"]
                    && MonitorSSHValidation.isValidAlias("user@demo-host")
                    && !MonitorSSHValidation.isValidAlias("bad host;id")
                    && !MonitorSSHValidation.isValidRemoteCommand("keyriven-monitor --json"),
                joined
            )
        } catch {
            check("monitor_core", false, String(describing: error))
        }

        let ok = checks.allSatisfy { $0.ok }
        let report = SmokeReport(
            ok: ok,
            platform: "macOS",
            version: coreVersion,
            bundleIdentifier: bundleIdentifier,
            appCount: appCount,
            checks: checks
        )
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        if let data = try? encoder.encode(report), let text = String(data: data, encoding: .utf8) {
            print(text)
            if let index = arguments.firstIndex(of: "--smoke-report"),
               index + 1 < arguments.count
            {
                let reportURL = URL(fileURLWithPath: arguments[index + 1])
                try? data.write(to: reportURL, options: .atomic)
            }
        }
        return ok ? 0 : 1
    }
}
