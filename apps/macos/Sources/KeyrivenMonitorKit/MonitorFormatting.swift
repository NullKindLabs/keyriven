import Foundation

/// Pure display formatting shared by dashboard cards, graphs and accessibility
/// labels. Deterministic and locale-independent where units matter.
public enum MonitorFormat {
    private static let byteUnits = ["B", "KiB", "MiB", "GiB", "TiB"]

    public static func bytes(_ value: UInt64) -> String {
        if value < 1024 {
            return "\(value) B"
        }
        var scaled = Double(value)
        var index = 0
        while scaled >= 1024 && index < byteUnits.count - 1 {
            scaled /= 1024
            index += 1
        }
        return String(format: "%.1f", scaled) + " " + byteUnits[index]
    }

    public static func percent(_ value: Double, fractionDigits: Int = 0) -> String {
        String(format: "%.\(fractionDigits)f%%", value)
    }

    public static func temperature(_ value: Double?) -> String {
        guard let value = value else { return "Unavailable" }
        return String(format: "%.1f °C", value)
    }

    public static func rate(_ value: Double?) -> String {
        guard let value = value else { return "Unavailable" }
        let bounded = max(0, value)
        if bounded < 1024 {
            return String(format: "%.0f B/s", bounded)
        }
        var scaled = bounded
        var index = 0
        while scaled >= 1024 && index < byteUnits.count - 1 {
            scaled /= 1024
            index += 1
        }
        return String(format: "%.1f", scaled) + " " + byteUnits[index] + "/s"
    }

    public static func uptime(_ seconds: UInt64?) -> String {
        guard let seconds = seconds else { return "Unavailable" }
        let totalMinutes = Int(seconds / 60)
        let days = totalMinutes / 1440
        let hours = (totalMinutes % 1440) / 60
        let minutes = totalMinutes % 60
        if days > 0 {
            return "\(days)d \(hours)h \(minutes)m"
        }
        if hours > 0 {
            return "\(hours)h \(minutes)m"
        }
        if minutes > 0 {
            return "\(minutes)m"
        }
        return "\(Int(seconds))s"
    }

    public static func relativeTime(since date: Date?, now: Date = Date()) -> String {
        guard let date = date else { return "Never" }
        let seconds = max(0, Int(now.timeIntervalSince(date)))
        if seconds < 5 {
            return "just now"
        }
        if seconds < 60 {
            return "\(seconds)s ago"
        }
        if seconds < 3600 {
            return "\(seconds / 60)m ago"
        }
        if seconds < 86_400 {
            return "\(seconds / 3600)h ago"
        }
        return "\(seconds / 86_400)d ago"
    }

    public static func batteryCharge(_ battery: BatteryMetrics) -> String {
        guard let capacity = battery.capacityPercent else { return "Unavailable" }
        return String(format: "%.0f%%", capacity)
    }

    public static func batteryHealth(_ battery: BatteryMetrics) -> String {
        guard let health = battery.healthPercent else { return "Unavailable" }
        return String(format: "%.0f%%", health)
    }

    public static func batteryEnergy(_ battery: BatteryMetrics) -> String {
        guard let full = battery.energyFullWh, let design = battery.energyDesignWh else {
            return "Unavailable"
        }
        return String(format: "%.1f / %.1f Wh", full, design)
    }

    public static func cycles(_ battery: BatteryMetrics) -> String {
        guard let cycles = battery.cycleCount else { return "Unknown" }
        return "\(cycles)"
    }

    public static func graphRange(_ series: [Double?], unit: String) -> String {
        let values = series.compactMap { $0 }
        guard let minimum = values.min(), let maximum = values.max() else {
            return "No samples yet"
        }
        return "min " + String(format: "%.0f", minimum)
            + " · max " + String(format: "%.0f", maximum) + " " + unit
    }
}
