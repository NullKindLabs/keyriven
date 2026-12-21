import Foundation
import XCTest
@testable import KeyrivenMonitorKit

final class MonitorSSHTests: XCTestCase {
    private var temporaryDirectories: [URL] = []

    override func tearDown() {
        for directory in temporaryDirectories {
            try? FileManager.default.removeItem(at: directory)
        }
        temporaryDirectories.removeAll()
        super.tearDown()
    }

    private func shellQuote(_ text: String) -> String {
        "'" + text.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }

    private func makeScript(_ body: String) throws -> URL {
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("keyriven-monitor-ssh-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        temporaryDirectories.append(directory)
        let url = directory.appendingPathComponent("fake-ssh")
        try ("#!/bin/sh\n" + body + "\n").write(to: url, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: url.path)
        return url
    }

    private func run(
        transport: MonitorSSHTransport,
        host: MonitorHostConfig,
        timeoutSeconds: Int = 8,
        cancelAfter: TimeInterval? = nil
    ) -> (result: Result<Data, MonitorTransportError>?, elapsed: TimeInterval) {
        let finished = expectation(description: "ssh fetch")
        let lock = NSLock()
        var captured: Result<Data, MonitorTransportError>?
        let started = Date()
        let task = transport.fetch(host: host, timeoutSeconds: timeoutSeconds) { result in
            lock.lock()
            if captured == nil {
                captured = result
            }
            lock.unlock()
            finished.fulfill()
        }
        if let cancelAfter = cancelAfter {
            DispatchQueue.global().asyncAfter(deadline: .now() + cancelAfter) {
                task.cancel()
            }
        }
        wait(for: [finished], timeout: 8)
        lock.lock()
        defer { lock.unlock() }
        return (captured, Date().timeIntervalSince(started))
    }

    func testChildEnvironmentStripsAiSecrets() {
        let sanitized = MonitorSSH.sanitizedEnvironment([
            "PATH": "/usr/bin",
            "HOME": "/tmp",
            "KEYRIVEN_AI_API_KEY": "secret-one",
            "OPENAI_API_KEY": "secret-two",
        ])
        XCTAssertEqual(sanitized["PATH"], "/usr/bin")
        XCTAssertEqual(sanitized["HOME"], "/tmp")
        XCTAssertNil(sanitized["KEYRIVEN_AI_API_KEY"])
        XCTAssertNil(sanitized["OPENAI_API_KEY"])
    }

    private func host(_ alias: String = "workstation-alias", command: String = "keyriven-monitor") -> MonitorHostConfig {
        MonitorHostConfig(id: "workstation", name: "Workstation", sshAlias: alias, remoteCommand: command)
    }

    // MARK: - Argv and validation

    func testArgumentsUseBatchModeAndLeaveHostVerificationAlone() {
        let args = MonitorSSH.arguments(
            alias: "workstation",
            remoteCommand: "keyriven-monitor",
            timeoutSeconds: 8
        )
        XCTAssertEqual(
            args,
            [
                "-T",
                "-o", "BatchMode=yes",
                "-o", "ConnectTimeout=8",
                "-o", "NumberOfPasswordPrompts=0",
                "--",
                "workstation",
                "keyriven-monitor",
            ]
        )
        let joined = args.joined(separator: " ")
        XCTAssertFalse(joined.contains("StrictHostKeyChecking"))
        XCTAssertFalse(joined.contains("UserKnownHostsFile"))
        XCTAssertFalse(joined.contains("/dev/null"))
        XCTAssertFalse(joined.contains("/bin/sh"))
        XCTAssertFalse(joined.contains("sshpass"))
        XCTAssertFalse(joined.contains("PasswordAuthentication=yes"))
        XCTAssertEqual(
            MonitorSSH.arguments(alias: "a", remoteCommand: "b", timeoutSeconds: 0)[4],
            "ConnectTimeout=2"
        )
        XCTAssertEqual(
            MonitorSSH.arguments(alias: "a", remoteCommand: "b", timeoutSeconds: 999)[4],
            "ConnectTimeout=30"
        )
    }

    func testValidationRejectsShellMetacharactersAndOptionInjection() {
        for alias in [
            "workstation",
            "user@host",
            "100.64.0.5",
            "workstation.tailnet.ts.net",
            "host:2222",
            "host+backup",
        ] {
            XCTAssertTrue(MonitorSSHValidation.isValidAlias(alias), alias)
        }
        for alias in [
            "",
            "bad host",
            "host;id",
            "host$(id)",
            "host`id`",
            "host\nother",
            "-oProxyCommand=sh",
            "host|cat",
            "host>file",
            "host&",
            "host'quote",
            "hôst",
            String(repeating: "a", count: 254),
        ] {
            XCTAssertFalse(MonitorSSHValidation.isValidAlias(alias), alias)
        }
        for command in ["keyriven-monitor", "/usr/bin/keyriven-monitor", "./keyriven-monitor", "bin/keyriven_monitor-2"] {
            XCTAssertTrue(MonitorSSHValidation.isValidRemoteCommand(command), command)
        }
        for command in [
            "",
            "keyriven-monitor --pretty",
            "keyriven-monitor;id",
            "keyriven-monitor$(id)",
            "keyriven-monitor`id`",
            "-keyriven-monitor",
            "~/keyriven-monitor",
            "bin/../evil",
            "keyriven-monitor|cat",
            "keyriven monitor",
            "\"/bin/sh\"",
        ] {
            XCTAssertFalse(MonitorSSHValidation.isValidRemoteCommand(command), command)
        }
    }

    func testInvalidRequestsFailWithoutLaunchingAnyProcess() throws {
        let transport = MonitorSSHTransport(sshPath: "/nonexistent/should-not-run")
        let badAlias = run(transport: transport, host: host("bad alias"))
        XCTAssertEqual(badAlias.result, .failure(.invalidRequest("Invalid SSH alias")))
        XCTAssertLessThan(badAlias.elapsed, 1)

        let badCommand = run(transport: transport, host: host("workstation", command: "keyriven-monitor --pretty"))
        XCTAssertEqual(badCommand.result, .failure(.invalidRequest("Invalid remote command")))
        XCTAssertLessThan(badCommand.elapsed, 1)
    }

    // MARK: - Mocked SSH executable (no network)

    func testMockedSSHSuccessPassesArgumentsAndReturnsFixture() throws {
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("keyriven-monitor-ssh-args-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        temporaryDirectories.append(directory)
        let argsFile = directory.appendingPathComponent("args.txt")
        let fixture = MonitorTestFixtures.url("snapshot_full.json")
        let script = try makeScript(
            """
            printf '%s\\n' "$@" > \(shellQuote(argsFile.path))
            cat \(shellQuote(fixture.path))
            """
        )
        let transport = MonitorSSHTransport(sshPath: script.path)
        let outcome = run(
            transport: transport,
            host: host("user@workstation", command: "/usr/bin/keyriven-monitor"),
            timeoutSeconds: 8
        )
        let data = try XCTUnwrap(try outcome.result?.get())
        let snapshot = try MonitorCore.parseSnapshot(json: String(decoding: data, as: UTF8.self))
        XCTAssertEqual(snapshot.host.hostname, "demo-workstation")
        let args = try String(contentsOf: argsFile, encoding: .utf8)
            .split(separator: "\n")
            .map(String.init)
        XCTAssertEqual(
            args,
            [
                "-T",
                "-o", "BatchMode=yes",
                "-o", "ConnectTimeout=8",
                "-o", "NumberOfPasswordPrompts=0",
                "--",
                "user@workstation",
                "/usr/bin/keyriven-monitor",
            ]
        )
    }

    func testMockedSSHNonZeroExitReportsBoundedStderr() throws {
        let script = try makeScript(
            """
            printf 'Permission denied (publickey).\\n' >&2
            exit 255
            """
        )
        let transport = MonitorSSHTransport(sshPath: script.path)
        let outcome = run(transport: transport, host: host())
        guard case .failure(.exited(let code, let stderr)) = outcome.result else {
            return XCTFail("unexpected result: \(String(describing: outcome.result))")
        }
        XCTAssertEqual(code, 255)
        XCTAssertTrue(stderr.contains("Permission denied (publickey)."))
        XCTAssertFalse(stderr.contains("\n"))
        XCTAssertLessThanOrEqual(stderr.count, 400)

        // Huge stderr stays bounded in the error message.
        let noisy = try makeScript(
            """
            head -c 5000 /dev/zero | tr '\\0' 'x' >&2
            exit 3
            """
        )
        let noisyOutcome = run(transport: MonitorSSHTransport(sshPath: noisy.path), host: host())
        guard case .failure(.exited(let noisyCode, let noisyStderr)) = noisyOutcome.result else {
            return XCTFail("unexpected result: \(String(describing: noisyOutcome.result))")
        }
        XCTAssertEqual(noisyCode, 3)
        XCTAssertLessThanOrEqual(noisyStderr.count, 400)
    }

    func testMockedSSHEmptyAndOversizedOutput() throws {
        let emptyScript = try makeScript("exit 0")
        let emptyOutcome = run(transport: MonitorSSHTransport(sshPath: emptyScript.path), host: host())
        XCTAssertEqual(emptyOutcome.result, .failure(.emptyOutput))

        let largeScript = try makeScript(
            """
            printf '{"schemaVersion":1,"missing":["'
            head -c 200 /dev/zero | tr '\\0' 'a'
            printf '"]}\\n'
            """
        )
        let largeTransport = MonitorSSHTransport(sshPath: largeScript.path, maxOutputBytes: 32)
        let largeOutcome = run(transport: largeTransport, host: host())
        XCTAssertEqual(largeOutcome.result, .failure(.outputTooLarge(32)))
    }

    func testMockedSSHLaunchFailure() {
        let transport = MonitorSSHTransport(sshPath: "/nonexistent/keyriven-fake-ssh")
        let outcome = run(transport: transport, host: host())
        guard case .failure(.launchFailed) = outcome.result else {
            return XCTFail("unexpected result: \(String(describing: outcome.result))")
        }
        XCTAssertLessThan(outcome.elapsed, 2)
    }

    func testMockedSSHTimeoutKillsProcessAndReportsTimeout() throws {
        let script = try makeScript("exec sleep 10")
        let transport = MonitorSSHTransport(sshPath: script.path)
        let outcome = run(transport: transport, host: host(), timeoutSeconds: 1)
        XCTAssertEqual(outcome.result, .failure(.timedOut(2)))
        XCTAssertLessThan(outcome.elapsed, 5)
    }

    func testMockedSSHCancellationCompletesWithCancelled() throws {
        let script = try makeScript("exec sleep 10")
        let transport = MonitorSSHTransport(sshPath: script.path)
        let outcome = run(transport: transport, host: host(), cancelAfter: 0.2)
        XCTAssertEqual(outcome.result, .failure(.cancelled))
        XCTAssertLessThan(outcome.elapsed, 3)
    }
}
