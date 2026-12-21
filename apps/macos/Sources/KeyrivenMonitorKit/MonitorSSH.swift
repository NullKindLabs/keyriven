import Foundation
#if os(Linux)
import Glibc
#elseif canImport(Darwin)
import Darwin
#endif

/// Failures from one SSH metrics fetch. Messages are bounded and contain no
/// credentials (the transport never handles passwords or passphrases).
public enum MonitorTransportError: Error, LocalizedError, Equatable {
    case invalidRequest(String)
    case launchFailed(String)
    case timedOut(Int)
    case exited(code: Int32, stderr: String)
    case outputTooLarge(Int)
    case emptyOutput
    case cancelled

    public var errorDescription: String? {
        switch self {
        case .invalidRequest(let message):
            return message
        case .launchFailed(let message):
            return "Could not start SSH: \(message)"
        case .timedOut(let seconds):
            return "SSH timed out after \(seconds) s"
        case .exited(let code, let stderr):
            return stderr.isEmpty ? "SSH exited with status \(code)" : "SSH exited with status \(code): \(stderr)"
        case .outputTooLarge(let bytes):
            return "Metrics output exceeded \(bytes) bytes"
        case .emptyOutput:
            return "SSH returned no metrics output"
        case .cancelled:
            return "SSH request was cancelled"
        }
    }
}

/// Asynchronous one-shot metrics transport. The production implementation is
/// `MonitorSSHTransport`; tests inject fixtures or fake local SSH scripts.
public protocol MonitorTransport {
    @discardableResult
    func fetch(
        host: MonitorHostConfig,
        timeoutSeconds: Int,
        completion: @escaping (Result<Data, MonitorTransportError>) -> Void
    ) -> MonitorCancellable
}

/// Defensive validation mirrored from the Rust config validator so even a
/// programmatically constructed request cannot pass option-looking aliases or
/// commands with shell syntax to the SSH client.
public enum MonitorSSHValidation {
    private static func isDigit(_ byte: UInt8) -> Bool { byte >= 48 && byte <= 57 }
    private static func isLetter(_ byte: UInt8) -> Bool {
        (byte >= 65 && byte <= 90) || (byte >= 97 && byte <= 122)
    }
    private static func isAlphanumeric(_ byte: UInt8) -> Bool {
        isDigit(byte) || isLetter(byte)
    }

    public static func isValidAlias(_ alias: String) -> Bool {
        let bytes = Array(alias.utf8)
        guard !bytes.isEmpty, bytes.count <= 253, bytes.first != 45 else { return false }
        return bytes.allSatisfy { byte in
            isAlphanumeric(byte)
                || byte == 46 // .
                || byte == 95 // _
                || byte == 64 // @
                || byte == 58 // :
                || byte == 45 // -
                || byte == 43 // +
        }
    }

    public static func isValidRemoteCommand(_ command: String) -> Bool {
        let bytes = Array(command.utf8)
        guard !bytes.isEmpty, bytes.count <= 200, bytes.first != 45 else { return false }
        guard bytes.allSatisfy({ byte in
            isAlphanumeric(byte) || byte == 46 || byte == 95 || byte == 47 || byte == 45
        }) else {
            return false
        }
        return !command.split(separator: "/", omittingEmptySubsequences: false).contains("..")
    }
}

/// Builds argv for the local, system OpenSSH client. No local shell is
/// involved and no password/passphrase prompting is permitted (`BatchMode`).
/// Host-key verification is deliberately left at OpenSSH's normal default
/// (`known_hosts` + `StrictHostKeyChecking=ask`, which fails closed in batch
/// mode for unknown/changed keys); we never pass `StrictHostKeyChecking=no` or
/// an alternate `UserKnownHostsFile`. Users keep their own `~/.ssh/config`
/// aliases, ProxyJump and Tailscale/LAN addresses.
public enum MonitorSSH {
    public static let defaultSSHPath = "/usr/bin/ssh"
    public static let secretEnvironmentNames: Set<String> = [
        "KEYRIVEN_AI_API_KEY",
        "OPENAI_API_KEY",
    ]

    /// Child processes must never inherit AI API keys from Keyriven's own environment.
    public static func sanitizedEnvironment(
        _ environment: [String: String] = ProcessInfo.processInfo.environment
    ) -> [String: String] {
        environment.filter { !secretEnvironmentNames.contains($0.key) }
    }

    public static func arguments(
        alias: String,
        remoteCommand: String,
        timeoutSeconds: Int
    ) -> [String] {
        let timeout = max(2, min(30, timeoutSeconds))
        return [
            "-T",
            "-o", "BatchMode=yes",
            "-o", "ConnectTimeout=\(timeout)",
            "-o", "NumberOfPasswordPrompts=0",
            "--",
            alias,
            remoteCommand,
        ]
    }
}

/// Runs the system `ssh` binary without a shell, with bounded output, a local
/// watchdog timeout and cancellation. Only stdout is returned; stderr is used
/// for a short diagnostic on non-zero exit.
public final class MonitorSSHTransport: MonitorTransport {
    public let sshPath: String
    public let maxOutputBytes: Int
    public let maxErrorBytes: Int

    public init(
        sshPath: String = MonitorSSH.defaultSSHPath,
        maxOutputBytes: Int = 262_144,
        maxErrorBytes: Int = 8_192
    ) {
        self.sshPath = sshPath
        self.maxOutputBytes = max(1, maxOutputBytes)
        self.maxErrorBytes = max(1, maxErrorBytes)
    }

    @discardableResult
    public func fetch(
        host: MonitorHostConfig,
        timeoutSeconds: Int,
        completion: @escaping (Result<Data, MonitorTransportError>) -> Void
    ) -> MonitorCancellable {
        guard MonitorSSHValidation.isValidAlias(host.sshAlias) else {
            completion(.failure(.invalidRequest("Invalid SSH alias")))
            return MonitorTask()
        }
        guard MonitorSSHValidation.isValidRemoteCommand(host.remoteCommand) else {
            completion(.failure(.invalidRequest("Invalid remote command")))
            return MonitorTask()
        }
        let timeout = max(2, min(30, timeoutSeconds))
        let process = Process()
        process.executableURL = URL(fileURLWithPath: sshPath)
        process.environment = MonitorSSH.sanitizedEnvironment()
        process.arguments = MonitorSSH.arguments(
            alias: host.sshAlias,
            remoteCommand: host.remoteCommand,
            timeoutSeconds: timeout
        )
        let stdoutPipe = Pipe()
        let stderrPipe = Pipe()
        process.standardOutput = stdoutPipe
        process.standardError = stderrPipe
        process.standardInput = FileHandle.nullDevice

        let state = RunState(process: process)
        let task = MonitorTask { [weak self] in
            if state.cancel() {
                self?.terminate(process)
            }
        }
        let maxOutput = maxOutputBytes
        let maxError = maxErrorBytes

        DispatchQueue.global(qos: .utility).async { [weak self] in
            if state.isCancelled {
                completion(.failure(.cancelled))
                return
            }
            do {
                try process.run()
            } catch {
                _ = state.finish()
                try? stdoutPipe.fileHandleForReading.close()
                try? stderrPipe.fileHandleForReading.close()
                completion(.failure(.launchFailed(error.localizedDescription)))
                return
            }
            // Close the parent's copies of the pipe write ends so readers see
            // EOF as soon as the child exits.
            try? stdoutPipe.fileHandleForWriting.close()
            try? stderrPipe.fileHandleForWriting.close()
            if state.markLaunched() {
                self?.terminate(process)
            }

            let capture = CaptureState()
            let readers = DispatchGroup()
            readers.enter()
            DispatchQueue.global(qos: .utility).async {
                let (data, overflow) = Self.readBounded(
                    stdoutPipe.fileHandleForReading,
                    limit: maxOutput
                )
                capture.setStdout(data, overflow: overflow)
                readers.leave()
            }
            readers.enter()
            DispatchQueue.global(qos: .utility).async {
                let (data, overflow) = Self.readBounded(
                    stderrPipe.fileHandleForReading,
                    limit: maxError
                )
                capture.setStderr(data, overflow: overflow)
                readers.leave()
            }

            let watchdog = DispatchWorkItem { [weak self] in
                if state.markTimedOut() {
                    self?.terminate(process)
                }
            }
            DispatchQueue.global(qos: .utility).asyncAfter(
                deadline: .now() + .seconds(timeout),
                execute: watchdog
            )

            process.waitUntilExit()
            watchdog.cancel()
            readers.wait()
            let outcome = state.finish()
            let captured = capture.snapshot()

            let result: Result<Data, MonitorTransportError>
            if outcome.cancelled {
                result = .failure(.cancelled)
            } else if outcome.timedOut {
                result = .failure(.timedOut(timeout))
            } else if captured.stdoutOverflow {
                result = .failure(.outputTooLarge(maxOutput))
            } else if process.terminationStatus != 0 {
                result = .failure(
                    .exited(
                        code: process.terminationStatus,
                        stderr: Self.cleanStderr(captured.stderr)
                    )
                )
            } else if captured.stdout.isEmpty {
                result = .failure(.emptyOutput)
            } else {
                result = .success(captured.stdout)
            }
            completion(result)
        }
        return task
    }

    private func terminate(_ process: Process) {
        guard process.isRunning else { return }
        process.terminate()
        let pid = process.processIdentifier
        DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + 0.5) {
            if process.isRunning, pid > 0 {
                kill(pid, SIGKILL)
            }
        }
    }

    private static func readBounded(_ handle: FileHandle, limit: Int) -> (Data, Bool) {
        var data = Data()
        var overflow = false
        while true {
            let chunk: Data?
            do {
                chunk = try handle.read(upToCount: 8192)
            } catch {
                break
            }
            guard let chunk = chunk, !chunk.isEmpty else { break }
            if data.count < limit {
                let room = limit - data.count
                if chunk.count <= room {
                    data.append(chunk)
                } else {
                    data.append(contentsOf: chunk.prefix(room))
                    overflow = true
                }
            } else {
                overflow = true
            }
        }
        return (data, overflow)
    }

    private static func cleanStderr(_ data: Data) -> String {
        let text = String(decoding: data, as: UTF8.self)
        let flattened = String(text.map { character in
            character.isNewline || character == "\t" ? " " : character
        })
        let collapsed = flattened.split(separator: " ").joined(separator: " ")
        return String(collapsed.prefix(400))
    }
}

private final class RunState {
    private let lock = NSLock()
    private let process: Process
    private var launched = false
    private var finished = false
    private var cancelled = false
    private var timedOut = false

    init(process: Process) {
        self.process = process
    }

    func markLaunched() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        launched = true
        return cancelled || timedOut
    }

    func finish() -> (cancelled: Bool, timedOut: Bool) {
        lock.lock()
        defer { lock.unlock() }
        finished = true
        return (cancelled, timedOut)
    }

    func cancel() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        if finished || cancelled {
            return false
        }
        cancelled = true
        return launched
    }

    func markTimedOut() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        if finished || timedOut || cancelled {
            return false
        }
        timedOut = true
        return launched
    }

    var isCancelled: Bool {
        lock.lock()
        defer { lock.unlock() }
        return cancelled
    }
}

private final class CaptureState {
    private let lock = NSLock()
    private var stdout = Data()
    private var stderr = Data()
    private var stdoutOverflow = false
    private var stderrOverflow = false

    func setStdout(_ data: Data, overflow: Bool) {
        lock.lock()
        stdout = data
        stdoutOverflow = overflow
        lock.unlock()
    }

    func setStderr(_ data: Data, overflow: Bool) {
        lock.lock()
        stderr = data
        stderrOverflow = overflow
        lock.unlock()
    }

    func snapshot() -> (stdout: Data, stderr: Data, stdoutOverflow: Bool, stderrOverflow: Bool) {
        lock.lock()
        defer { lock.unlock() }
        return (stdout, stderr, stdoutOverflow, stderrOverflow)
    }
}
