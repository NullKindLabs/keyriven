import Foundation
import XCTest
@testable import KeyrivenBridge

final class KeyrivenCoreTests: XCTestCase {
    private func temporaryUsagePath(_ name: String) -> URL {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("keyriven-bridge-tests-\(name)-\(UUID().uuidString)", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir.appendingPathComponent("usage.json")
    }

    private func sampleApps() -> [CoreApp] {
        [
            CoreApp(
                id: "com.apple.Safari",
                name: "Safari",
                subtitle: "Application",
                keywords: ["browser", "web"],
                iconRef: "/Applications/Safari.app",
                launchTarget: "/Applications/Safari.app"
            ),
            CoreApp(
                id: "com.apple.Notes",
                name: "Notes",
                subtitle: "Application",
                keywords: ["memo"],
                iconRef: "/System/Applications/Notes.app",
                launchTarget: "/System/Applications/Notes.app"
            ),
            CoreApp(
                id: "com.apple.calculator",
                name: "Calculator",
                subtitle: "Application",
                keywords: ["math"],
                iconRef: "/System/Applications/Calculator.app",
                launchTarget: "/System/Applications/Calculator.app"
            ),
        ]
    }

    func testVersionIdentifiesSharedCoreAndProtocol() throws {
        let version = KeyrivenCore.version
        XCTAssertTrue(version.contains("keyriven-core"), version)
        XCTAssertTrue(version.contains("jsonl-protocol-1"), version)
    }

    func testCalculatorAndUnsupportedPrefixesUseRustCore() throws {
        let core = try KeyrivenCore()
        try core.setCatalog(sampleApps())

        let calc = try core.search(query: "= 2+2", now: 1_760_000_000)
        XCTAssertEqual(calc.mode, "calculator")
        XCTAssertEqual(calc.results.count, 1)
        XCTAssertEqual(calc.results[0].title, "4")
        XCTAssertEqual(calc.results[0].resultKind, .calculator)
        XCTAssertEqual(calc.results[0].resultAction, .copy)
        XCTAssertEqual(calc.results[0].value, "4")
        XCTAssertTrue(calc.results[0].actionable)
        XCTAssertNil(calc.fileQuery)

        let shell = try core.search(query: "> echo nope", now: 1_760_000_000)
        XCTAssertEqual(shell.mode, "hint")
        XCTAssertNil(shell.fileQuery)
        XCTAssertEqual(shell.results.count, 1)
        XCTAssertEqual(shell.results[0].resultKind, .hint)
        XCTAssertFalse(shell.results[0].actionable)
        XCTAssertEqual(shell.results[0].resultAction, .none)
    }

    func testAiRoutingAndPortableShapingStayOffline() throws {
        let core = try KeyrivenCore()
        let submit = try core.search(query: "? what is 2+2", files: [], filesReady: true, now: 1_760_000_000)
        XCTAssertEqual(submit.mode, "ai")
        XCTAssertNil(submit.fileQuery)
        let row = try XCTUnwrap(submit.results.first)
        XCTAssertEqual(row.id, "ai:submit")
        XCTAssertEqual(row.resultKind, .ai)
        XCTAssertEqual(row.title, "Ask AI")
        XCTAssertEqual(row.resultAction, .askAi)
        XCTAssertTrue(row.actionable)
        XCTAssertEqual(row.value, "what is 2+2")

        let bare = try core.search(query: "?", files: [], filesReady: true, now: 1_760_000_000)
        XCTAssertEqual(bare.mode, "hint")
        XCTAssertNil(bare.fileQuery)
        XCTAssertTrue(bare.results.allSatisfy { !$0.actionable })

        let defaults = try KeyrivenAi.defaults()
        XCTAssertFalse(defaults.baseUrl.isEmpty)
        XCTAssertEqual(defaults.model, "gpt-4o-mini")

        let prepared = try KeyrivenAi.prepare(
            query: "? what is 2+2?",
            baseUrl: "https://api.example.test/v1/",
            model: "mock-model"
        )
        XCTAssertEqual(prepared.question, "what is 2+2?")
        XCTAssertEqual(prepared.endpoint, "https://api.example.test/v1/chat/completions")
        XCTAssertFalse(prepared.goEndpoint)
        XCTAssertTrue(prepared.bodyJson.contains("mock-model"))
        XCTAssertTrue(prepared.bodyJson.contains("what is 2+2?"))

        let goPrepared = try KeyrivenAi.prepare(
            query: "? hello",
            baseUrl: "https://opencode.ai/inference/go/openai/v1",
            model: "glm-5.3-flash"
        )
        XCTAssertTrue(goPrepared.goEndpoint)
        let lookalike = try KeyrivenAi.prepare(
            query: "? hello",
            baseUrl: "https://opencode.ai.evil.test/inference/go/openai/v1",
            model: "glm-5.3-flash"
        )
        XCTAssertFalse(lookalike.goEndpoint)

        let answer = try KeyrivenAi.parseResponse(
            #"{"choices":[{"message":{"role":"assistant","content":"  Mock answer: 4  "}}]}"#
        )
        XCTAssertEqual(answer, "Mock answer: 4")

        XCTAssertThrowsError(try KeyrivenAi.prepare(query: "?", baseUrl: "", model: "")) { error in
            XCTAssertTrue((error as? KeyrivenAiFailure)?.message.contains("after '?'") ?? false)
        }
        XCTAssertThrowsError(try KeyrivenAi.parseResponse("not json secret-question")) { error in
            let message = (error as? KeyrivenAiFailure)?.message ?? ""
            XCTAssertTrue(message.contains("Unexpected AI response"))
            XCTAssertFalse(message.contains("secret-question"))
        }
        XCTAssertThrowsError(try KeyrivenAi.parseResponse(#"{"choices":"secret-question test-key"}"#)) { error in
            let message = (error as? KeyrivenAiFailure)?.message ?? ""
            XCTAssertTrue(message.contains("Unexpected AI response"))
            XCTAssertFalse(message.contains("secret-question"))
            XCTAssertFalse(message.contains("test-key"))
        }

        let diagnostic = KeyrivenAi.httpErrorMessage(
            status: 400,
            body: #"{"error":{"type":"invalid_request_error","code":"missing_required_parameter","message":"secret question test-key"}}"#
        )
        XCTAssertTrue(diagnostic.contains("HTTP 400"))
        XCTAssertTrue(diagnostic.contains("type: invalid_request_error"))
        XCTAssertTrue(diagnostic.contains("code: missing_required_parameter"))
        XCTAssertLessThan(diagnostic.count, 256)
        XCTAssertFalse(diagnostic.contains("secret question"))
        XCTAssertFalse(diagnostic.contains("test-key"))
    }

    func testAppRankingAndFrecencyAreOwnedByCore() throws {
        let usage = temporaryUsagePath("frecency")
        defer { try? FileManager.default.removeItem(at: usage.deletingLastPathComponent()) }
        let core = try KeyrivenCore(usagePath: usage.path)
        try core.setCatalog(sampleApps())

        let ranked = try core.search(query: "cal", files: [], filesReady: true, now: 1_760_000_000)
        XCTAssertEqual(ranked.results.first?.title, "Calculator")
        XCTAssertEqual(ranked.results.first?.resultAction, .launchApp)
        XCTAssertEqual(ranked.results.first?.value, "/System/Applications/Calculator.app")

        let before = try core.search(query: "", files: [], filesReady: true, now: 1_760_000_000)
        XCTAssertEqual(before.results.first?.title, "Calculator")

        // Notes starts alphabetically ahead of Safari; one recorded use moves it up.
        let notes = try XCTUnwrap(rankedApps(core).first { $0.title == "Notes" })
        XCTAssertTrue(core.recordUse(for: notes, now: 1_760_000_000))
        let after = try core.search(query: "", files: [], filesReady: true, now: 1_760_000_000)
        XCTAssertEqual(after.results.first?.title, "Notes")
        XCTAssertGreaterThan(after.results[0].score, after.results[1].score)

        let raw = try String(contentsOf: usage, encoding: .utf8)
        XCTAssertFalse(raw.contains("Notes"))
        XCTAssertFalse(raw.contains("/System/Applications"))
    }

    func testMonitorCommandCoreResultKeepsAppPrefixedIDAndUsageIdentity() throws {
        let usage = temporaryUsagePath("monitor-command")
        defer { try? FileManager.default.removeItem(at: usage.deletingLastPathComponent()) }
        let core = try KeyrivenCore(usagePath: usage.path)
        let monitorID = "io.github.prakhar-1005.keyriven.monitor-command"
        try core.setCatalog([
            CoreApp(
                id: "com.example.alpha",
                name: "Alpha",
                subtitle: "Application",
                keywords: ["alpha"],
                iconRef: "/Applications/Alpha.app",
                launchTarget: "/Applications/Alpha.app"
            ),
            CoreApp(
                id: monitorID,
                name: "Keyriven Monitor",
                subtitle: "Command · Remote host dashboard",
                keywords: ["monitor", "hosts", "remote", "ssh", "metrics", "dashboard"],
                iconRef: "symbol:waveform.path.ecg",
                launchTarget: ""
            ),
        ])

        let search = try core.search(query: "key", files: [], filesReady: true, now: 1_760_000_000)
        let result = try XCTUnwrap(search.results.first)
        XCTAssertEqual(result.id, "app:\(monitorID)")
        XCTAssertEqual(result.kind, "app")
        XCTAssertEqual(result.resultKind, .app)
        XCTAssertEqual(result.title, "Keyriven Monitor")
        XCTAssertEqual(result.action, "launch_app")
        XCTAssertEqual(result.resultAction, .launchApp)
        XCTAssertEqual(result.value, monitorID, "empty launchTarget falls back to catalog id")
        XCTAssertTrue(result.actionable)

        let empty = try core.search(query: "", files: [], filesReady: true, now: 1_760_000_000)
        XCTAssertEqual(empty.results.count, 2)
        XCTAssertEqual(empty.results.first?.title, "Alpha")
        XCTAssertEqual(empty.results[1].id, "app:\(monitorID)")
        XCTAssertEqual(empty.results.filter { $0.id == "app:\(monitorID)" }.count, 1)

        XCTAssertEqual(empty.results[1].score, 0)
        XCTAssertTrue(core.recordUse(for: result, now: 1_760_000_000))
        let afterUse = try core.search(query: "", files: [], filesReady: true, now: 1_760_000_000)
        XCTAssertEqual(afterUse.results[1].id, "app:\(monitorID)")
        XCTAssertGreaterThan(afterUse.results[1].score, 0)
        let raw = try String(contentsOf: usage, encoding: .utf8)
        XCTAssertFalse(raw.contains(monitorID))
        XCTAssertFalse(raw.contains("Keyriven Monitor"))
    }

    func testFileRoutingSpotlightBatchAndIndexedIndex() throws {
        let core = try KeyrivenCore()
        try core.setCatalog(sampleApps())

        let pending = try core.search(query: "report", files: [], filesReady: false, now: 1_760_000_000)
        XCTAssertEqual(pending.mode, "launcher")
        XCTAssertEqual(pending.fileQuery, "report")
        XCTAssertFalse(pending.filesReady)
        XCTAssertEqual(pending.results.first?.resultKind, .hint)
        XCTAssertFalse(pending.results.first?.actionable ?? true)

        let files = [
            CoreFile(path: "/Users/demo/Documents/report-final.pdf", subtitle: "File · Documents"),
            CoreFile(path: "/Users/demo/Documents/unrelated.txt", subtitle: "File · Documents"),
        ]
        let ready = try core.search(query: "report", files: files, filesReady: true, now: 1_760_000_000)
        XCTAssertTrue(ready.filesReady)
        XCTAssertEqual(ready.results.first?.title, "report-final.pdf")
        XCTAssertEqual(ready.results.first?.resultKind, .file)
        XCTAssertEqual(ready.results.first?.resultAction, .openFile)
        XCTAssertEqual(ready.results.first?.value, "/Users/demo/Documents/report-final.pdf")
        XCTAssertFalse(ready.results.contains { $0.title == "unrelated.txt" })

        let slash = try core.search(query: "/report", files: files, filesReady: true, now: 1_760_000_000)
        XCTAssertEqual(slash.mode, "file_only")
        XCTAssertEqual(slash.fileQuery, "report")
        XCTAssertTrue(slash.results.allSatisfy { $0.resultKind == .file })

        try core.setFiles(files)
        let indexed = try core.search(
            query: "report",
            files: [],
            filesReady: true,
            useIndexedFiles: true,
            now: 1_760_000_000
        )
        XCTAssertEqual(indexed.results.first?.kind, "file")
        XCTAssertEqual(indexed.results.first?.value, "/Users/demo/Documents/report-final.pdf")
    }

    private func rankedApps(_ core: KeyrivenCore) throws -> [CoreResult] {
        let response = try core.search(query: "", files: [], filesReady: true, now: 1_760_000_000)
        return response.results.filter { $0.resultKind == .app }
    }
    func testPersonalizationFavoritesAliasesSnippetsAndContextActionsStayLocal() throws {
        let usage = temporaryUsagePath("features")
        defer { try? FileManager.default.removeItem(at: usage.deletingLastPathComponent()) }
        let core = try KeyrivenCore(usagePath: usage.path)
        try core.setCatalog(sampleApps())

        let prefs = CorePersonalization(
            favorites: [CoreFavorite(kind: "app", key: "/Applications/Safari.app")],
            quicklinks: [CoreQuicklink(label: "GitHub", url: "https://github.com", alias: "gh")],
            snippets: [CoreSnippet(name: "sig", text: "Regards {date}")],
            clipboardEnabled: true,
            clipboardPaused: false,
            clipboardExclusions: ["password="]
        )
        let saved = try core.setPersonalization(prefs)
        XCTAssertEqual(saved.quicklinks.first?.alias, "gh")
        XCTAssertTrue(saved.clipboardEnabled)
        XCTAssertTrue(FileManager.default.fileExists(atPath: usage.deletingLastPathComponent()
            .appendingPathComponent("personalization.json").path))

        let empty = try core.search(query: "", files: [], filesReady: true, now: 1_760_000_000)
        XCTAssertEqual(empty.results.first?.title, "Safari")

        let alias = try core.search(query: "gh", files: [], filesReady: true, now: 1_760_000_000)
        XCTAssertEqual(alias.results.first?.resultKind, .quicklink)
        XCTAssertEqual(alias.results.first?.resultAction, .openUrl)
        XCTAssertEqual(alias.results.first?.value, "https://github.com")

        let snippet = try core.search(
            query: "!sig",
            files: [],
            filesReady: true,
            now: 1_760_000_000,
            date: "2026-12-22"
        )
        XCTAssertEqual(snippet.mode, "snippet")
        XCTAssertEqual(snippet.results.first?.resultKind, .snippet)
        XCTAssertEqual(snippet.results.first?.resultAction, .copy)
        XCTAssertEqual(snippet.results.first?.value, "Regards 2026-12-22")
        XCTAssertNil(snippet.fileQuery)

        // Persisted locally and reloaded by a fresh session.
        let reloaded = try KeyrivenCore(usagePath: usage.path)
        try reloaded.setCatalog(sampleApps())
        let reloadedSnippet = try reloaded.search(
            query: "!sig",
            files: [],
            filesReady: true,
            now: 1_760_000_000,
            date: "2026-12-22"
        )
        XCTAssertEqual(reloadedSnippet.results.first?.value, "Regards 2026-12-22")
        let reloadedAlias = try reloaded.search(query: "gh", files: [], filesReady: true, now: 1_760_000_000)
        XCTAssertEqual(reloadedAlias.results.first?.value, "https://github.com")

        var invalid = try reloaded.personalization()
        invalid.quicklinks.append(CoreQuicklink(label: "Bad", url: "javascript:alert(1)", alias: "bad"))
        XCTAssertThrowsError(try reloaded.setPersonalization(invalid))
        XCTAssertEqual(try reloaded.personalization().quicklinks.first?.url, "https://github.com")

        let toggled = try reloaded.toggleFavorite(kind: "quicklink", key: "https://github.com")
        XCTAssertTrue(toggled.favorite)
        XCTAssertTrue(toggled.personalization.favorites.contains {
            $0.kind == "quicklink" && $0.key == "https://github.com"
        })
        let untoggled = try reloaded.toggleFavorite(kind: "quicklink", key: "https://github.com")
        XCTAssertFalse(untoggled.favorite)

        let calc = try reloaded.search(query: "= 2+2", files: [], filesReady: true, now: 1_760_000_000)
        let calcResult = try XCTUnwrap(calc.results.first)
        let calcActions = reloaded.contextActions(for: calcResult, favorite: false)
        XCTAssertEqual(calcActions.map(\.kind), ["copy"])
        XCTAssertEqual(calcActions.first?.label, "Copy result")

        let appResult = try XCTUnwrap(reloaded.search(query: "safari", files: [], filesReady: true, now: 1_760_000_000).results.first)
        let appActions = reloaded.contextActions(for: appResult, favorite: false)
        XCTAssertTrue(appActions.contains { $0.kind == "open_app" })
        XCTAssertTrue(appActions.contains { $0.kind == "add_favorite" })
        XCTAssertFalse(appActions.contains { ["delete", "clear", "run", "shell"].contains($0.kind) })

        try reloaded.setFiles([
            CoreFile(path: "/Users/demo/report.pdf", subtitle: "File · Documents"),
        ])
        let fileResult = try XCTUnwrap(reloaded.search(
            query: "/report",
            files: [],
            filesReady: true,
            useIndexedFiles: true,
            now: 1_760_000_000
        ).results.first)
        let fileActions = reloaded.contextActions(for: fileResult, favorite: false)
        XCTAssertEqual(fileActions.map(\.kind), ["open_file", "reveal_file", "copy_path"])
    }

    func testClipboardHistoryIsOptInBoundedPrivateAndPausable() throws {
        let usage = temporaryUsagePath("clipboard")
        defer { try? FileManager.default.removeItem(at: usage.deletingLastPathComponent()) }
        let core = try KeyrivenCore(usagePath: usage.path)
        let now = UInt64(Date().timeIntervalSince1970)

        let disabled = core.clipboardRecord(text: "hello", source: "macos", now: now)
        XCTAssertFalse(disabled.recorded)
        XCTAssertEqual(disabled.reason, "disabled")

        var prefs = try core.personalization()
        prefs.clipboardEnabled = true
        prefs.clipboardExclusions = ["password="]
        _ = try core.setPersonalization(prefs)

        let sensitive = core.clipboardRecord(text: "secret", source: "macos", sensitive: true, now: now)
        XCTAssertFalse(sensitive.recorded)
        XCTAssertEqual(sensitive.reason, "platform-sensitive")
        let excluded = core.clipboardRecord(text: "password=hunter2", source: "macos", now: now)
        XCTAssertEqual(excluded.reason, "excluded")
        let recorded = core.clipboardRecord(text: "hello clipboard local note", source: "macos", now: now)
        XCTAssertTrue(recorded.recorded)
        let id = try XCTUnwrap(recorded.id)

        var list = try core.clipboardList(query: "clipboard")
        XCTAssertTrue(list.enabled)
        XCTAssertEqual(list.entries.count, 1)
        XCTAssertEqual(list.entries.first?.text, "hello clipboard local note")
        XCTAssertEqual(list.entries.first?.pinned, false)
        XCTAssertTrue(FileManager.default.fileExists(atPath: usage.deletingLastPathComponent()
            .appendingPathComponent("clipboard-history.json").path))

        try core.clipboardPin(id: id, pinned: true)
        list = try core.clipboardList()
        XCTAssertEqual(list.entries.first?.pinned, true)

        prefs = try core.personalization()
        prefs.clipboardPaused = true
        _ = try core.setPersonalization(prefs)
        let paused = core.clipboardRecord(text: "while paused", source: "macos", now: now + 1)
        XCTAssertEqual(paused.reason, "paused")
        XCTAssertEqual(try core.clipboardList().entries.count, 1)

        // Reloaded session keeps pinned history and searches via `~` locally.
        let reloaded = try KeyrivenCore(usagePath: usage.path)
        XCTAssertEqual(try reloaded.clipboardList().entries.first?.pinned, true)
        let search = try reloaded.search(query: "~ clipboard", files: [], filesReady: true, now: now + 2)
        XCTAssertEqual(search.mode, "clipboard")
        XCTAssertEqual(search.results.first?.resultAction, .copy)
        XCTAssertEqual(search.results.first?.value, "hello clipboard local note")
        let actions = reloaded.contextActions(for: try XCTUnwrap(search.results.first), favorite: false)
        XCTAssertTrue(actions.contains { $0.kind == "copy" })
        XCTAssertTrue(actions.contains { $0.kind == "preview" })

        XCTAssertTrue(try reloaded.clipboardDelete(id: id))
        XCTAssertTrue(try reloaded.clipboardList().entries.isEmpty)
        prefs = try reloaded.personalization()
        prefs.clipboardPaused = false
        _ = try reloaded.setPersonalization(prefs)
        let another = reloaded.clipboardRecord(text: "a", source: "macos", now: now + 3)
        XCTAssertTrue(another.recorded)
        XCTAssertEqual(try reloaded.clipboardClear(), 1)
        XCTAssertTrue(try reloaded.clipboardList().entries.isEmpty)
    }

    func testCommandsUsageRetentionAndClipboardManagementThroughBridge() throws {
        let usage = temporaryUsagePath("commands-management")
        defer { try? FileManager.default.removeItem(at: usage.deletingLastPathComponent()) }
        let core = try KeyrivenCore(usagePath: usage.path)
        try core.setCatalog([
            CoreApp(id: "cbm", name: "CBM", subtitle: "Application", keywords: [], iconRef: "/Applications/CBM.app", launchTarget: "/Applications/CBM.app"),
            CoreApp(id: "snap", name: "Snap", subtitle: "Application", keywords: [], iconRef: "/Applications/Snap.app", launchTarget: "/Applications/Snap.app"),
        ])

        var prefs = CorePersonalization(
            snippets: [CoreSnippet(name: "sig", text: "Regards {date}")],
            clipboardEnabled: true,
            clipboardExclusions: ["password="],
            clipboardRetentionDays: 1
        )
        _ = try core.setPersonalization(prefs)

        let cb = try core.search(query: "cb", files: [], filesReady: true, now: 1_760_000_000)
        let command = try XCTUnwrap(cb.results.first)
        XCTAssertEqual(command.id, "command:clipboard-history")
        XCTAssertEqual(command.resultKind, .command)
        XCTAssertEqual(command.resultAction, .openCommand)
        XCTAssertEqual(command.value, "~")
        let sn = try core.search(query: "sn", files: [], filesReady: true, now: 1_760_000_000)
        XCTAssertEqual(sn.results.first?.id, "command:snippets")
        XCTAssertEqual(sn.results.first?.value, "!")
        let existingSnippet = try core.search(
            query: "!sig",
            files: [],
            filesReady: true,
            now: 1_760_000_000,
            date: "2026-12-22"
        )
        XCTAssertEqual(existingSnippet.results.first?.value, "Regards 2026-12-22")

        // Queries starting with cb/sn remain normal app searches.
        XCTAssertEqual(try core.search(query: "cbm", files: [], filesReady: true, now: 1_760_000_000).results.first?.id, "app:cbm")
        XCTAssertTrue(try core.search(query: "cb report", files: [], filesReady: true, now: 1_760_000_000).results.allSatisfy { $0.resultKind != .command })
        XCTAssertTrue(try core.search(query: "snap", files: [], filesReady: true, now: 1_760_000_000).results.allSatisfy { $0.resultKind != .command })

        // User quicklink aliases win over command shortcuts.
        prefs.quicklinks = [CoreQuicklink(label: "CB Link", url: "https://example.com/cb", alias: "cb")]
        _ = try core.setPersonalization(prefs)
        let claimed = try core.search(query: "cb", files: [], filesReady: true, now: 1_760_000_000)
        XCTAssertEqual(claimed.results.first?.resultKind, .quicklink)
        XCTAssertTrue(claimed.results.allSatisfy { $0.resultKind != .command })
        prefs.quicklinks = []
        _ = try core.setPersonalization(prefs)

        // Command usage is recorded by result id, bounded, hashed-only and persistent.
        let now = UInt64(Date().timeIntervalSince1970)
        for _ in 0..<12 {
            XCTAssertTrue(core.recordUse(for: command, now: now))
        }
        let boosted = try core.search(query: "cb", files: [], filesReady: true, now: now + 10)
        XCTAssertGreaterThan(boosted.results.first?.score ?? 0, 300)
        XCTAssertLessThanOrEqual(boosted.results.first?.score ?? 999, 350)
        let rawUsage = try String(contentsOf: usage, encoding: .utf8)
        XCTAssertFalse(rawUsage.contains("clipboard-history"))
        XCTAssertFalse(rawUsage.contains("Regards"))
        XCTAssertTrue(rawUsage.contains("entries"))
        let reloaded = try KeyrivenCore(usagePath: usage.path)
        try reloaded.setCatalog([
            CoreApp(id: "cbm", name: "CBM", subtitle: "Application", keywords: [], iconRef: "/Applications/CBM.app", launchTarget: "/Applications/CBM.app"),
        ])
        let persistedCommand = try reloaded.search(query: "cb", files: [], filesReady: true, now: now + 10)
        XCTAssertGreaterThan(persistedCommand.results.first?.score ?? 0, 300)

        // Clipboard text never appears in ordinary search; command rows are static.
        let unpinned = reloaded.clipboardRecord(text: "secret clipboard alpha", source: "macos", now: now)
        XCTAssertTrue(unpinned.recorded)
        let pinned = reloaded.clipboardRecord(text: "pinned keep note", source: "macos", now: now + 1)
        XCTAssertTrue(pinned.recorded)
        XCTAssertNotNil(pinned.id)
        try reloaded.clipboardPin(id: try XCTUnwrap(pinned.id), pinned: true)
        let plainSearch = try reloaded.search(query: "secret alpha", files: [], filesReady: true, now: now + 2)
        XCTAssertTrue(plainSearch.results.allSatisfy { $0.resultKind != .clipboard })
        XCTAssertFalse(plainSearch.results.contains { $0.value.contains("secret clipboard") || $0.title.contains("secret") })
        let commandSearch = try reloaded.search(query: "clipboard", files: [], filesReady: true, now: now + 2)
        XCTAssertTrue(commandSearch.results.allSatisfy { $0.resultKind != .clipboard })

        // Configured 1-day retention hides expired unpinned rows; pinned survives.
        let afterTwoDays = now + 2 * 86_400 + 5
        let clipRows = try reloaded.search(query: "~", files: [], filesReady: true, now: afterTwoDays)
        XCTAssertEqual(clipRows.results.count, 1)
        let clipRow = try XCTUnwrap(clipRows.results.first)
        XCTAssertEqual(clipRow.id, "clipboard:\(try XCTUnwrap(pinned.id))")
        XCTAssertEqual(clipRow.pinned, true)
        let list = try reloaded.clipboardList()
        XCTAssertEqual(list.retentionDays, 1)
        XCTAssertEqual(list.entries.count, 1)

        let pinnedActions = reloaded.contextActions(for: clipRow, favorite: false)
        XCTAssertTrue(pinnedActions.contains { $0.kind == "unpin_clipboard" })
        XCTAssertTrue(pinnedActions.contains { $0.kind == "delete_clipboard" })
        XCTAssertTrue(pinnedActions.contains { $0.kind == "clear_clipboard" })
        XCTAssertFalse(pinnedActions.contains { $0.kind == "pin_clipboard" })

        // Clear removes pinned entries too, persists across restart and keeps retention.
        XCTAssertEqual(try reloaded.clipboardClear(), 1)
        let afterClear = try KeyrivenCore(usagePath: usage.path)
        XCTAssertEqual(try afterClear.personalization().clipboardRetentionDays, 1)
        XCTAssertTrue(try afterClear.clipboardList().entries.isEmpty)

        prefs.clipboardRetentionDays = 0
        XCTAssertThrowsError(try reloaded.setPersonalization(prefs))
        XCTAssertEqual(try reloaded.personalization().clipboardRetentionDays, 1)

        // Shortening then extending retention prunes expired entries on disk
        // using the stricter window; they cannot reappear after restart.
        var retentionPrefs = try afterClear.personalization()
        retentionPrefs.clipboardRetentionDays = 30
        _ = try afterClear.setPersonalization(retentionPrefs)
        let oldNow = now > 10 * 86_400 ? now - 10 * 86_400 : 0
        XCTAssertTrue(
            try afterClear.clipboardRecord(
                text: "shortened old secret",
                source: "macos",
                now: oldNow
            ).recorded
        )
        retentionPrefs.clipboardRetentionDays = 1
        _ = try afterClear.setPersonalization(retentionPrefs)
        retentionPrefs.clipboardRetentionDays = 30
        _ = try afterClear.setPersonalization(retentionPrefs)
        let clipboardPath = usage.deletingLastPathComponent()
            .appendingPathComponent("clipboard-history.json")
        let rawClipboard = try String(contentsOf: clipboardPath, encoding: .utf8)
        XCTAssertFalse(rawClipboard.contains("shortened old secret"))
        let restarted = try KeyrivenCore(usagePath: usage.path)
        XCTAssertEqual(try restarted.personalization().clipboardRetentionDays, 30)
        XCTAssertTrue(try restarted.clipboardList().entries.isEmpty)
    }

}
