import Foundation
import XCTest
@testable import KeyrivenMonitorKit

final class MonitorFormattingTests: XCTestCase {
    func testBytePercentTemperatureAndRateFormatting() {
        XCTAssertEqual(MonitorFormat.bytes(0), "0 B")
        XCTAssertEqual(MonitorFormat.bytes(1023), "1023 B")
        XCTAssertEqual(MonitorFormat.bytes(1024), "1.0 KiB")
        XCTAssertEqual(MonitorFormat.bytes(1536), "1.5 KiB")
        XCTAssertEqual(MonitorFormat.bytes(1024 * 1024), "1.0 MiB")
        XCTAssertEqual(MonitorFormat.bytes(1024 * 1024 * 1024), "1.0 GiB")
        XCTAssertEqual(MonitorFormat.percent(37.2), "37%")
        XCTAssertEqual(MonitorFormat.percent(37.56, fractionDigits: 1), "37.6%")
        XCTAssertEqual(MonitorFormat.temperature(54), "54.0 °C")
        XCTAssertEqual(MonitorFormat.temperature(nil), "Unavailable")
        XCTAssertEqual(MonitorFormat.rate(0), "0 B/s")
        XCTAssertEqual(MonitorFormat.rate(1024), "1.0 KiB/s")
        XCTAssertEqual(MonitorFormat.rate(1536), "1.5 KiB/s")
        XCTAssertEqual(MonitorFormat.rate(1024 * 1024 * 3), "3.0 MiB/s")
        XCTAssertEqual(MonitorFormat.rate(nil), "Unavailable")
        XCTAssertEqual(MonitorFormat.rate(-5), "0 B/s")
    }

    func testUptimeAndRelativeTimeFormatting() {
        XCTAssertEqual(MonitorFormat.uptime(nil), "Unavailable")
        XCTAssertEqual(MonitorFormat.uptime(0), "0s")
        XCTAssertEqual(MonitorFormat.uptime(59), "59s")
        XCTAssertEqual(MonitorFormat.uptime(60), "1m")
        XCTAssertEqual(MonitorFormat.uptime(3600), "1h 0m")
        XCTAssertEqual(MonitorFormat.uptime(93_784), "1d 2h 3m")

        let now = Date(timeIntervalSince1970: 1_760_000_000)
        XCTAssertEqual(MonitorFormat.relativeTime(since: nil, now: now), "Never")
        XCTAssertEqual(MonitorFormat.relativeTime(since: now, now: now), "just now")
        XCTAssertEqual(
            MonitorFormat.relativeTime(since: now.addingTimeInterval(-12), now: now),
            "12s ago"
        )
        XCTAssertEqual(
            MonitorFormat.relativeTime(since: now.addingTimeInterval(-120), now: now),
            "2m ago"
        )
        XCTAssertEqual(
            MonitorFormat.relativeTime(since: now.addingTimeInterval(-7200), now: now),
            "2h ago"
        )
        XCTAssertEqual(
            MonitorFormat.relativeTime(since: now.addingTimeInterval(-172_800), now: now),
            "2d ago"
        )
        XCTAssertEqual(
            MonitorFormat.relativeTime(since: now.addingTimeInterval(30), now: now),
            "just now"
        )
    }

    func testBatteryAndGraphFormatting() throws {
        let full = try MonitorTestFixtures.snapshot("snapshot_full.json")
        let battery = try XCTUnwrap(full.battery)
        XCTAssertEqual(MonitorFormat.batteryCharge(battery), "82%")
        XCTAssertEqual(MonitorFormat.batteryHealth(battery), "91%")
        XCTAssertEqual(MonitorFormat.batteryEnergy(battery), "48.2 / 52.9 Wh")
        XCTAssertEqual(MonitorFormat.cycles(battery), "123")

        let partial = BatteryMetrics(
            present: true,
            capacityPercent: nil,
            status: "Unknown",
            charging: false,
            healthPercent: nil,
            energyFullWh: nil,
            energyDesignWh: nil,
            cycleCount: nil
        )
        XCTAssertEqual(MonitorFormat.batteryCharge(partial), "Unavailable")
        XCTAssertEqual(MonitorFormat.batteryHealth(partial), "Unavailable")
        XCTAssertEqual(MonitorFormat.batteryEnergy(partial), "Unavailable")
        XCTAssertEqual(MonitorFormat.cycles(partial), "Unknown")

        XCTAssertEqual(MonitorFormat.graphRange([12.0, nil, 40.0], unit: "%"), "min 12 · max 40 %")
        XCTAssertEqual(MonitorFormat.graphRange([nil, nil], unit: "%"), "No samples yet")
    }

    func testMetricHistoryIsBoundedAndDropsOldestSamples() {
        var history = MetricHistory(capacity: 3)
        for index in 0..<5 {
            history.append(
                HistorySample(
                    timestamp: TimeInterval(index),
                    cpuPercent: Double(index),
                    memoryPercent: index % 2 == 0 ? Double(index) * 10 : nil,
                    temperatureC: index == 4 ? 70 : nil,
                    rxBytesPerSec: Double(index) * 100,
                    txBytesPerSec: Double(index) * 10
                )
            )
        }
        XCTAssertEqual(history.samples.count, 3)
        XCTAssertEqual(history.samples.map { $0.timestamp }, [2, 3, 4])
        XCTAssertEqual(history.cpuSeries, [2, 3, 4])
        XCTAssertEqual(history.memorySeries, [20, nil, 40])
        XCTAssertEqual(history.temperatureSeries, [nil, nil, 70])
        XCTAssertEqual(history.rxSeries, [200, 300, 400])
        XCTAssertEqual(history.txSeries, [20, 30, 40])

        let resizedDown = history.withCapacity(2)
        XCTAssertEqual(resizedDown.capacity, 2)
        XCTAssertEqual(resizedDown.samples.map { $0.timestamp }, [3, 4])
        let resizedUp = history.withCapacity(10)
        XCTAssertEqual(resizedUp.capacity, 10)
        XCTAssertEqual(resizedUp.samples.count, 3)

        let clamped = MetricHistory(
            capacity: 0,
            samples: [HistorySample(timestamp: 1, cpuPercent: 1), HistorySample(timestamp: 2, cpuPercent: 2)]
        )
        XCTAssertEqual(clamped.capacity, 1)
        XCTAssertEqual(clamped.samples.map { $0.timestamp }, [2])
    }
}
