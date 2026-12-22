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
}
