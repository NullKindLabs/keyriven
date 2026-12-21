import Foundation
@testable import KeyrivenMonitorKit

enum MonitorTestFixtures {
    static func url(_ name: String) -> URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .appendingPathComponent("Fixtures")
            .appendingPathComponent(name)
    }

    static func data(_ name: String) throws -> Data {
        try Data(contentsOf: url(name))
    }

    static func string(_ name: String) throws -> String {
        String(decoding: try data(name), as: UTF8.self)
    }

    static func snapshot(_ name: String) throws -> HostSnapshot {
        try MonitorCore.parseSnapshot(json: try string(name))
    }
}

final class ManualScheduler {
    struct Entry {
        let delay: TimeInterval
        let work: () -> Void
        let task: MonitorTask
    }

    private(set) var entries: [Entry] = []

    var scheduler: MonitorEngine.Scheduler {
        { [weak self] delay, work in
            let task = MonitorTask()
            self?.entries.append(Entry(delay: delay, work: work, task: task))
            return task
        }
    }

    var activeIndices: [Int] {
        entries.indices.filter { !entries[$0].task.isCancelled }
    }

    var activeDelays: [TimeInterval] {
        activeIndices.map { entries[$0].delay }
    }

    func fire(_ index: Int) {
        entries[index].work()
    }
}

final class MockTransport: MonitorTransport {
    struct Request {
        let host: MonitorHostConfig
        let timeoutSeconds: Int
        let completion: (Result<Data, MonitorTransportError>) -> Void
    }

    private let lock = NSLock()
    private var storedRequests: [Request] = []
    private var storedTasks: [MonitorTask] = []

    var requests: [Request] {
        lock.lock()
        defer { lock.unlock() }
        return storedRequests
    }

    var tasks: [MonitorTask] {
        lock.lock()
        defer { lock.unlock() }
        return storedTasks
    }

    @discardableResult
    func fetch(
        host: MonitorHostConfig,
        timeoutSeconds: Int,
        completion: @escaping (Result<Data, MonitorTransportError>) -> Void
    ) -> MonitorCancellable {
        let task = MonitorTask()
        lock.lock()
        storedRequests.append(
            Request(host: host, timeoutSeconds: timeoutSeconds, completion: completion)
        )
        storedTasks.append(task)
        lock.unlock()
        return task
    }

    func complete(_ index: Int, with result: Result<Data, MonitorTransportError>) {
        requests[index].completion(result)
    }

    func requestIndex(for hostId: String, after count: Int = 0) -> Int? {
        let all = requests
        guard count < all.count else { return nil }
        return all[count...].firstIndex { $0.host.id == hostId }
    }
}

func waitUntil(
    timeout: TimeInterval = 3,
    _ condition: @escaping () -> Bool
) -> Bool {
    let deadline = Date().addingTimeInterval(timeout)
    while Date() < deadline {
        if condition() {
            return true
        }
        Thread.sleep(forTimeInterval: 0.002)
    }
    return condition()
}
