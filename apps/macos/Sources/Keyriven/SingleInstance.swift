import Darwin
import Foundation

/// File-lock based single-instance guard. A second launch notifies the running
/// process through the distributed notification center and exits. The lock
/// file carries `starting`/`ready` so the second process waits until the
/// first instance's observers and controller exist before toggling it.
final class SingleInstance {
    static let toggleNotification = Notification.Name("io.github.prakhar-1005.keyriven.macos.toggle")
    static let showMonitorNotification = Notification.Name("io.github.prakhar-1005.keyriven.macos.monitor")

    private let directory: URL
    private var descriptor: Int32 = -1

    init(directory: URL = AppCatalog.applicationSupportDirectory()) {
        self.directory = directory
    }

    deinit {
        release()
    }

    private var lockURL: URL {
        directory.appendingPathComponent("instance.lock")
    }

    func acquire() -> Bool {
        let lockURL = self.lockURL
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let fd = open(lockURL.path, O_CREAT | O_RDWR, 0o600)
        guard fd >= 0 else {
            // Fail open: locking problems must never prevent the launcher from
            // starting. Hotkey registration still prevents duplicate shortcuts.
            return true
        }
        if flock(fd, LOCK_EX | LOCK_NB) == 0 {
            descriptor = fd
            writeState("starting")
            return true
        }
        close(fd)
        return false
    }

    /// Mark the running instance as fully initialized (observers registered,
    /// controller ready). A second launch waits for this before posting.
    func markReady() {
        writeState("ready")
    }

    func release() {
        guard descriptor >= 0 else { return }
        flock(descriptor, LOCK_UN)
        close(descriptor)
        descriptor = -1
    }

    private func writeState(_ state: String) {
        guard descriptor >= 0 else { return }
        let data = Data(state.utf8)
        _ = ftruncate(descriptor, 0)
        _ = lseek(descriptor, 0, SEEK_SET)
        data.withUnsafeBytes { rawBuffer in
            guard let base = rawBuffer.baseAddress else { return }
            _ = write(descriptor, base, rawBuffer.count)
        }
    }

    static func waitForReadyState(
        in directory: URL = AppCatalog.applicationSupportDirectory(),
        timeout: TimeInterval = 2.0
    ) -> Bool {
        let lockURL = directory.appendingPathComponent("instance.lock")
        let deadline = Date().addingTimeInterval(timeout)
        while true {
            if let data = try? Data(contentsOf: lockURL),
               let state = String(data: data, encoding: .utf8)?
                   .trimmingCharacters(in: .whitespacesAndNewlines),
               state == "ready"
            {
                return true
            }
            if Date() >= deadline {
                return false
            }
            Thread.sleep(forTimeInterval: 0.02)
        }
    }

    /// Wait until the running first instance has registered its observers,
    /// then toggle it (or open Monitor) exactly once.
    static func notifyRunningInstance(
        showMonitor: Bool = false,
        directory: URL = AppCatalog.applicationSupportDirectory()
    ) {
        _ = waitForReadyState(in: directory, timeout: 2.0)
        DistributedNotificationCenter.default().postNotificationName(
            showMonitor ? showMonitorNotification : toggleNotification,
            object: nil,
            userInfo: nil,
            deliverImmediately: true
        )
    }
}
