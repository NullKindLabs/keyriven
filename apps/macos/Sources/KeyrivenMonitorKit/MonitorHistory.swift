import Foundation

/// One local history point recorded after a successful poll. History lives
/// only in memory on the Mac, bounded by `MonitorConfig.historyPoints`.
public struct HistorySample: Equatable {
    public var timestamp: TimeInterval
    public var cpuPercent: Double
    public var memoryPercent: Double?
    public var temperatureC: Double?
    public var rxBytesPerSec: Double?
    public var txBytesPerSec: Double?

    public init(
        timestamp: TimeInterval,
        cpuPercent: Double,
        memoryPercent: Double? = nil,
        temperatureC: Double? = nil,
        rxBytesPerSec: Double? = nil,
        txBytesPerSec: Double? = nil
    ) {
        self.timestamp = timestamp
        self.cpuPercent = cpuPercent
        self.memoryPercent = memoryPercent
        self.temperatureC = temperatureC
        self.rxBytesPerSec = rxBytesPerSec
        self.txBytesPerSec = txBytesPerSec
    }
}

/// Fixed-capacity ring buffer of samples. Appending beyond capacity drops the
/// oldest sample so memory use stays bounded even after days of polling.
public struct MetricHistory: Equatable {
    public let capacity: Int
    public private(set) var samples: [HistorySample]

    public init(capacity: Int, samples: [HistorySample] = []) {
        let boundedCapacity = max(1, capacity)
        self.capacity = boundedCapacity
        if samples.count > boundedCapacity {
            self.samples = Array(samples.suffix(boundedCapacity))
        } else {
            self.samples = samples
        }
    }

    public mutating func append(_ sample: HistorySample) {
        samples.append(sample)
        if samples.count > capacity {
            samples.removeFirst(samples.count - capacity)
        }
    }

    public func withCapacity(_ newCapacity: Int) -> MetricHistory {
        MetricHistory(capacity: newCapacity, samples: samples)
    }

    public var cpuSeries: [Double?] {
        samples.map { Optional($0.cpuPercent) }
    }

    public var memorySeries: [Double?] {
        samples.map { $0.memoryPercent }
    }

    public var temperatureSeries: [Double?] {
        samples.map { $0.temperatureC }
    }

    public var rxSeries: [Double?] {
        samples.map { $0.rxBytesPerSec }
    }

    public var txSeries: [Double?] {
        samples.map { $0.txBytesPerSec }
    }
}
