import Foundation

public enum MonitorConnectivity: String, Equatable {
    case unknown
    case online
    case offline
}

/// Everything the dashboard needs for one configured host. History and alerts
/// are per-host; nothing is persisted to disk or sent anywhere.
public struct MonitorHostState: Equatable {
    public var config: MonitorHostConfig
    public var connectivity: MonitorConnectivity
    public var snapshot: HostSnapshot?
    public var history: MetricHistory
    public var lastSuccessAt: Date?
    public var lastAttemptAt: Date?
    public var lastError: String?
    public var failureCount: Int
    public var isPolling: Bool
    public var activeAlerts: [MonitorAlert]
    public var activeAlertKinds: [String]

    public init(config: MonitorHostConfig, historyCapacity: Int) {
        self.config = config
        self.connectivity = .unknown
        self.snapshot = nil
        self.history = MetricHistory(capacity: historyCapacity)
        self.lastSuccessAt = nil
        self.lastAttemptAt = nil
        self.lastError = nil
        self.failureCount = 0
        self.isPolling = false
        self.activeAlerts = []
        self.activeAlertKinds = []
    }

    public var hasAlert: Bool {
        !activeAlerts.isEmpty
    }
}

/// Owns polling state for all configured hosts: independent async polls,
/// connectivity, bounded local history, opt-in alert transitions and
/// exponential backoff. All mutations and callbacks happen on `callbackQueue`
/// (the main queue in the app); transports complete asynchronously.
public final class MonitorEngine {
    public typealias Scheduler = (_ delay: TimeInterval, _ work: @escaping () -> Void) -> MonitorCancellable

    public private(set) var config: MonitorConfig
    public private(set) var configError: String?
    public private(set) var isRunning: Bool = false

    /// Called with a host id for host updates, or nil for global changes.
    public var onChange: ((String?) -> Void)?
    /// Called once when an opt-in alert becomes active for a host.
    public var onAlertRaised: ((MonitorAlert, MonitorHostConfig) -> Void)?
    /// Called once when a previously active alert clears.
    public var onAlertCleared: ((String, MonitorHostConfig) -> Void)?

    private let transport: MonitorTransport
    private let callbackQueue: DispatchQueue
    private let scheduler: Scheduler
    private let now: () -> Date
    private let maxBackoffSeconds: TimeInterval

    private var hostStates: [String: MonitorHostState] = [:]
    private var hostOrder: [String] = []
    private var scheduledTasks: [String: MonitorCancellable] = [:]
    private var inFlightTasks: [String: MonitorCancellable] = [:]
    private var generation: UInt64 = 0

    public init(
        config: MonitorConfig,
        configError: String? = nil,
        transport: MonitorTransport,
        callbackQueue: DispatchQueue = .main,
        scheduler: Scheduler? = nil,
        now: @escaping () -> Date = Date.init,
        maxBackoffSeconds: TimeInterval = 120
    ) {
        self.config = config
        self.configError = configError
        self.transport = transport
        self.callbackQueue = callbackQueue
        self.now = now
        self.maxBackoffSeconds = max(1, maxBackoffSeconds)
        let scheduleQueue = callbackQueue
        self.scheduler = scheduler ?? { delay, work in
            let item = DispatchWorkItem { work() }
            scheduleQueue.asyncAfter(deadline: .now() + max(0, delay), execute: item)
            return MonitorTask { item.cancel() }
        }
        rebuildStates(preserving: [:])
    }

    // MARK: - Read-only state accessors

    public var isEnabled: Bool {
        config.enabled && configError == nil
    }

    public var orderedHostStates: [MonitorHostState] {
        hostOrder.compactMap { hostStates[$0] }
    }

    public var activeAlerts: [MonitorAlert] {
        orderedHostStates.flatMap { $0.activeAlerts }
    }

    public func state(for hostId: String) -> MonitorHostState? {
        hostStates[hostId]
    }

    /// Delay before the next poll after `failureCount` consecutive failures:
    /// base interval doubled per failure, capped at `maximum`, never shorter
    /// than the configured base interval.
    public static func backoffDelay(
        baseInterval: Int,
        failureCount: Int,
        maximum: TimeInterval = 120
    ) -> TimeInterval {
        let base = TimeInterval(max(1, baseInterval))
        let failures = max(1, failureCount)
        let exponent = Double(min(failures - 1, 20))
        let raw = base * pow(2.0, exponent)
        let capped = min(maximum, raw)
        return max(base, capped)
    }

    // MARK: - Lifecycle

    public func start() {
        guard isEnabled else {
            onChange?(nil)
            return
        }
        guard !isRunning else { return }
        isRunning = true
        generation &+= 1
        onChange?(nil)
        for hostId in hostOrder {
            pollHost(hostId)
        }
    }

    public func stop() {
        let wasRunning = isRunning
        isRunning = false
        generation &+= 1
        cancelAllTimers()
        let pending = Array(inFlightTasks.values)
        inFlightTasks.removeAll()
        for task in pending {
            task.cancel()
        }
        for hostId in hostOrder {
            hostStates[hostId]?.isPolling = false
        }
        if wasRunning {
            onChange?(nil)
        }
    }

    /// Replace configuration (after Rust validation), preserving in-memory
    /// history/snapshot for hosts whose alias and command are unchanged.
    /// Restarts polling if the engine was running and remains enabled.
    public func updateConfig(_ newConfig: MonitorConfig, error: String? = nil) {
        let wasRunning = isRunning
        stop()
        config = newConfig
        configError = error
        rebuildStates(preserving: hostStates)
        for hostId in hostOrder {
            hostStates[hostId]?.isPolling = false
        }
        onChange?(nil)
        if wasRunning && isEnabled {
            start()
        }
    }

    /// Immediately poll every host that is not already in flight, cancelling
    /// pending backoff timers. Backoff resets on the next success.
    public func refreshNow() {
        guard isEnabled, isRunning else {
            onChange?(nil)
            return
        }
        for hostId in hostOrder {
            cancelTimer(for: hostId)
            guard let state = hostStates[hostId], !state.isPolling else { continue }
            pollHost(hostId)
        }
    }

    private func rebuildStates(preserving old: [String: MonitorHostState]) {
        var next: [String: MonitorHostState] = [:]
        var order: [String] = []
        let capacity = max(1, config.historyPoints)
        for host in config.hosts where next[host.id] == nil {
            var state: MonitorHostState
            if let previous = old[host.id],
               previous.config.sshAlias == host.sshAlias,
               previous.config.remoteCommand == host.remoteCommand
            {
                state = previous
                state.config = host
                state.history = previous.history.withCapacity(capacity)
                state.isPolling = false
            } else {
                state = MonitorHostState(config: host, historyCapacity: capacity)
            }
            next[host.id] = state
            order.append(host.id)
        }
        hostStates = next
        hostOrder = order
    }

    // MARK: - Polling

    private func pollHost(_ hostId: String) {
        guard isEnabled, isRunning, var state = hostStates[hostId], !state.isPolling else {
            return
        }
        cancelTimer(for: hostId)
        state.isPolling = true
        state.lastAttemptAt = now()
        hostStates[hostId] = state
        let pollGeneration = generation
        let hostConfig = state.config
        let timeout = max(2, min(30, config.sshTimeoutSeconds))
        onChange?(hostId)
        let task = transport.fetch(host: hostConfig, timeoutSeconds: timeout) { [weak self] result in
            guard let self = self else { return }
            self.callbackQueue.async {
                self.finishPoll(
                    hostId: hostId,
                    hostConfig: hostConfig,
                    result: result,
                    generation: pollGeneration
                )
            }
        }
        if generation == pollGeneration, hostStates[hostId]?.isPolling == true {
            inFlightTasks[hostId] = task
        } else {
            task.cancel()
        }
    }

    private func finishPoll(
        hostId: String,
        hostConfig: MonitorHostConfig,
        result: Result<Data, MonitorTransportError>,
        generation: UInt64
    ) {
        guard generation == self.generation, isRunning, var state = hostStates[hostId] else {
            return
        }
        inFlightTasks[hostId] = nil
        state.isPolling = false
        switch result {
        case .failure(let error):
            if case .cancelled = error {
                hostStates[hostId] = state
                return
            }
            applyFailure(
                &state,
                message: Self.boundedMessage(error.localizedDescription),
                hostConfig: hostConfig
            )
        case .success(let data):
            let text = String(decoding: data, as: UTF8.self)
            do {
                let snapshot = try MonitorCore.parseSnapshot(json: text)
                applySuccess(&state, snapshot: snapshot, hostConfig: hostConfig)
            } catch {
                applyFailure(
                    &state,
                    message: Self.boundedMessage("Invalid metrics output: \(error.localizedDescription)"),
                    hostConfig: hostConfig
                )
            }
        }
        hostStates[hostId] = state
        onChange?(hostId)
        scheduleNext(for: hostId)
    }

    private func applySuccess(
        _ state: inout MonitorHostState,
        snapshot: HostSnapshot,
        hostConfig: MonitorHostConfig
    ) {
        let timestamp = now()
        state.snapshot = snapshot
        state.connectivity = .online
        state.lastSuccessAt = timestamp
        state.lastError = nil
        state.failureCount = 0
        state.history.append(
            HistorySample(
                timestamp: timestamp.timeIntervalSince1970,
                cpuPercent: snapshot.cpu.usagePercent,
                memoryPercent: snapshot.memory?.usedPercent,
                temperatureC: snapshot.cpu.temperatureC,
                rxBytesPerSec: snapshot.network?.rxBytesPerSec,
                txBytesPerSec: snapshot.network?.txBytesPerSec
            )
        )
        updateAlerts(&state, reachable: true, snapshot: snapshot, hostConfig: hostConfig)
    }

    private func applyFailure(
        _ state: inout MonitorHostState,
        message: String,
        hostConfig: MonitorHostConfig
    ) {
        state.connectivity = .offline
        state.lastError = message
        state.failureCount += 1
        updateAlerts(&state, reachable: false, snapshot: nil, hostConfig: hostConfig)
    }

    private func updateAlerts(
        _ state: inout MonitorHostState,
        reachable: Bool,
        snapshot: HostSnapshot?,
        hostConfig: MonitorHostConfig
    ) {
        do {
            let evaluation = try MonitorCore.evaluateAlerts(
                alerts: config.alerts,
                hostId: hostConfig.id,
                hostName: hostConfig.name,
                reachable: reachable,
                snapshot: snapshot,
                previousActive: state.activeAlertKinds
            )
            state.activeAlerts = evaluation.active
            state.activeAlertKinds = evaluation.active.map { $0.kind }
            for alert in evaluation.raised {
                onAlertRaised?(alert, hostConfig)
            }
            for kind in evaluation.cleared {
                onAlertCleared?(kind, hostConfig)
            }
        } catch {
            state.activeAlerts = []
            state.activeAlertKinds = []
        }
    }

    private func scheduleNext(for hostId: String) {
        guard isEnabled, isRunning, let state = hostStates[hostId] else { return }
        cancelTimer(for: hostId)
        let delay: TimeInterval
        if state.connectivity == .offline {
            delay = Self.backoffDelay(
                baseInterval: config.pollIntervalSeconds,
                failureCount: max(1, state.failureCount),
                maximum: maxBackoffSeconds
            )
        } else {
            delay = TimeInterval(max(1, config.pollIntervalSeconds))
        }
        let scheduledGeneration = generation
        let task = scheduler(delay) { [weak self] in
            guard let self = self else { return }
            self.callbackQueue.async {
                guard scheduledGeneration == self.generation, self.isRunning else { return }
                self.pollHost(hostId)
            }
        }
        scheduledTasks[hostId] = task
    }

    private func cancelTimer(for hostId: String) {
        scheduledTasks[hostId]?.cancel()
        scheduledTasks[hostId] = nil
    }

    private func cancelAllTimers() {
        for task in scheduledTasks.values {
            task.cancel()
        }
        scheduledTasks.removeAll()
    }

    private static func boundedMessage(_ message: String) -> String {
        let flattened = message.split(whereSeparator: { $0.isNewline }).joined(separator: " ")
        return String(flattened.prefix(240))
    }

    deinit {
        for task in scheduledTasks.values { task.cancel() }
        for task in inFlightTasks.values { task.cancel() }
    }
}
