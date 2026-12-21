import Foundation

/// Cancellation handle returned by transports and schedulers.
public protocol MonitorCancellable: AnyObject {
    func cancel()
}

/// Small thread-safe one-shot cancellation token shared by SSH polls and
/// scheduled timer work.
public final class MonitorTask: MonitorCancellable {
    private let lock = NSLock()
    private var cancelled = false
    private var onCancel: (() -> Void)?

    public init(onCancel: (() -> Void)? = nil) {
        self.onCancel = onCancel
    }

    public func cancel() {
        lock.lock()
        if cancelled {
            lock.unlock()
            return
        }
        cancelled = true
        let action = onCancel
        onCancel = nil
        lock.unlock()
        action?()
    }

    public var isCancelled: Bool {
        lock.lock()
        defer { lock.unlock() }
        return cancelled
    }
}
