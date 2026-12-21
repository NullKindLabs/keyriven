import AppKit
import KeyrivenMonitorKit

/// Flipped container so dashboard content starts at the top of a scroll view.
final class FlippedView: NSView {
    override var isFlipped: Bool { true }
}

/// Small circular connectivity / status indicator.
final class MonitorStatusDot: NSView {
    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        translatesAutoresizingMaskIntoConstraints = false
        wantsLayer = true
        layer?.cornerRadius = 4
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    func setColor(_ color: NSColor) {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            layer?.backgroundColor = color.cgColor
        }
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        if let color = currentColor {
            setColor(color)
        }
    }

    private var currentColor: NSColor?

    func update(color: NSColor) {
        currentColor = color
        setColor(color)
    }
}

/// Selectable host row in the sidebar. Uses a button accessibility role and
/// supports VoiceOver press as well as mouse/keyboard selection.
final class MonitorHostRowView: NSView {
    var onSelect: (() -> Void)?

    private let accentBar = NSView()
    private let dot = MonitorStatusDot()
    private let nameLabel = NSTextField(labelWithString: "")
    private let summaryLabel = NSTextField(labelWithString: "")
    private let alertIcon = NSImageView()
    private var selected = false

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        translatesAutoresizingMaskIntoConstraints = false
        wantsLayer = true
        layer?.cornerRadius = 10

        accentBar.translatesAutoresizingMaskIntoConstraints = false
        accentBar.wantsLayer = true
        accentBar.layer?.cornerRadius = 1.5
        accentBar.isHidden = true
        addSubview(accentBar)

        nameLabel.font = PaletteTheme.font(13.5, weight: .medium)
        nameLabel.textColor = PaletteTheme.primaryText
        nameLabel.lineBreakMode = .byTruncatingTail
        nameLabel.maximumNumberOfLines = 1
        nameLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        nameLabel.translatesAutoresizingMaskIntoConstraints = false
        addSubview(nameLabel)

        summaryLabel.font = PaletteTheme.font(11.5, weight: .regular)
        summaryLabel.textColor = PaletteTheme.secondaryText
        summaryLabel.lineBreakMode = .byTruncatingTail
        summaryLabel.maximumNumberOfLines = 1
        summaryLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        summaryLabel.translatesAutoresizingMaskIntoConstraints = false
        addSubview(summaryLabel)

        alertIcon.translatesAutoresizingMaskIntoConstraints = false
        alertIcon.imageScaling = .scaleProportionallyUpOrDown
        alertIcon.isHidden = true
        addSubview(alertIcon)

        addSubview(dot)

        NSLayoutConstraint.activate([
            heightAnchor.constraint(equalToConstant: 52),
            accentBar.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 0),
            accentBar.topAnchor.constraint(equalTo: topAnchor, constant: 10),
            accentBar.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -10),
            accentBar.widthAnchor.constraint(equalToConstant: 3),

            dot.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 13),
            dot.centerYAnchor.constraint(equalTo: centerYAnchor),
            dot.widthAnchor.constraint(equalToConstant: 8),
            dot.heightAnchor.constraint(equalToConstant: 8),

            nameLabel.leadingAnchor.constraint(equalTo: dot.trailingAnchor, constant: 10),
            nameLabel.trailingAnchor.constraint(lessThanOrEqualTo: alertIcon.leadingAnchor, constant: -6),
            nameLabel.topAnchor.constraint(equalTo: topAnchor, constant: 9),

            summaryLabel.leadingAnchor.constraint(equalTo: nameLabel.leadingAnchor),
            summaryLabel.trailingAnchor.constraint(lessThanOrEqualTo: alertIcon.leadingAnchor, constant: -6),
            summaryLabel.topAnchor.constraint(equalTo: nameLabel.bottomAnchor, constant: 2),

            alertIcon.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -10),
            alertIcon.centerYAnchor.constraint(equalTo: centerYAnchor),
            alertIcon.widthAnchor.constraint(equalToConstant: 13),
            alertIcon.heightAnchor.constraint(equalToConstant: 13),
        ])

        setAccessibilityElement(true)
        setAccessibilityRole(.button)
        setAccessibilityEnabled(true)
        updateAppearance()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    override var acceptsFirstResponder: Bool { true }

    override func mouseDown(with event: NSEvent) {
        onSelect?()
    }

    override func accessibilityPerformPress() -> Bool {
        onSelect?()
        return true
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        updateAppearance()
    }

    func configure(state: MonitorHostState?, selected: Bool) {
        self.selected = selected
        guard let state = state else {
            nameLabel.stringValue = ""
            summaryLabel.stringValue = ""
            alertIcon.isHidden = true
            updateAppearance()
            return
        }
        let name = state.config.name
        nameLabel.stringValue = name

        let dotColor: NSColor
        let statusText: String
        switch state.connectivity {
        case .online:
            dotColor = PaletteTheme.success
            statusText = "Online"
        case .offline:
            dotColor = PaletteTheme.danger
            statusText = "Offline"
        case .unknown:
            dotColor = PaletteTheme.placeholderText
            statusText = state.isPolling ? "Checking" : "Not checked"
        }
        dot.update(color: dotColor)

        var summaryParts: [String] = []
        if state.isPolling && state.connectivity == .unknown {
            summaryParts.append("Checking…")
        } else if let snapshot = state.snapshot {
            if state.connectivity == .offline {
                summaryParts.append("Offline")
            }
            summaryParts.append("CPU \(MonitorFormat.percent(snapshot.cpu.usagePercent))")
            if let memory = snapshot.memory {
                summaryParts.append("RAM \(MonitorFormat.percent(memory.usedPercent))")
            }
        } else if state.connectivity == .offline {
            summaryParts.append("Offline")
        } else {
            summaryParts.append(statusText)
        }
        summaryLabel.stringValue = summaryParts.joined(separator: " · ")

        if state.activeAlerts.isEmpty {
            alertIcon.isHidden = true
        } else {
            let critical = state.activeAlerts.contains { $0.severity == "critical" }
            alertIcon.isHidden = false
            alertIcon.image = NSImage(systemSymbolName: "exclamationmark.triangle.fill", accessibilityDescription: nil)
            alertIcon.contentTintColor = critical ? PaletteTheme.danger : PaletteTheme.warning
        }

        let alertText = state.activeAlerts.isEmpty
            ? ""
            : ", \(state.activeAlerts.count) alert\(state.activeAlerts.count == 1 ? "" : "s")"
        let memoryText = state.snapshot?.memory.map { ", memory \(MonitorFormat.percent($0.usedPercent))" } ?? ""
        let cpuText = state.snapshot.map { ", CPU \(MonitorFormat.percent($0.cpu.usagePercent))" } ?? ""
        let label = "\(name), \(statusText)\(cpuText)\(memoryText)\(alertText)"
        setAccessibilityLabel(label)
        setAccessibilityValue(summaryLabel.stringValue)
        setAccessibilityHelp("Select \(name) to show its metrics and history.")
        updateAppearance()
    }

    private func updateAppearance() {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            layer?.backgroundColor = selected
                ? PaletteTheme.selectionBackground.cgColor
                : NSColor.clear.cgColor
            accentBar.layer?.backgroundColor = PaletteTheme.accent.cgColor
        }
        accentBar.isHidden = !selected
    }
}

/// Rounded metric card with title, large value, detail and optional secondary
/// line. Exposes a combined accessibility value for VoiceOver.
final class MonitorCardView: NSView {
    private let titleLabel = NSTextField(labelWithString: "")
    private let valueLabel = NSTextField(labelWithString: "")
    private let detailLabel = NSTextField(labelWithString: "")
    private let secondaryLabel = NSTextField(labelWithString: "")

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        translatesAutoresizingMaskIntoConstraints = false
        wantsLayer = true
        layer?.cornerRadius = 12
        layer?.borderWidth = 1

        titleLabel.font = PaletteTheme.font(10.5, weight: .semibold)
        titleLabel.textColor = PaletteTheme.secondaryText
        titleLabel.lineBreakMode = .byTruncatingTail
        titleLabel.maximumNumberOfLines = 1

        valueLabel.font = PaletteTheme.monospacedFont(23, weight: .semibold)
        valueLabel.textColor = PaletteTheme.primaryText
        valueLabel.lineBreakMode = .byTruncatingTail
        valueLabel.maximumNumberOfLines = 1

        detailLabel.font = PaletteTheme.font(12, weight: .medium)
        detailLabel.textColor = PaletteTheme.primaryText
        detailLabel.lineBreakMode = .byTruncatingTail
        detailLabel.maximumNumberOfLines = 1

        secondaryLabel.font = PaletteTheme.font(11, weight: .regular)
        secondaryLabel.textColor = PaletteTheme.secondaryText
        secondaryLabel.lineBreakMode = .byTruncatingTail
        secondaryLabel.maximumNumberOfLines = 1

        let stack = NSStackView(views: [titleLabel, valueLabel, detailLabel, secondaryLabel])
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 2
        stack.setCustomSpacing(5, after: titleLabel)
        stack.setCustomSpacing(4, after: valueLabel)
        stack.translatesAutoresizingMaskIntoConstraints = false
        addSubview(stack)

        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 14),
            stack.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -14),
            stack.topAnchor.constraint(equalTo: topAnchor, constant: 12),
            stack.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -12),
            heightAnchor.constraint(greaterThanOrEqualToConstant: 116),
        ])

        setAccessibilityElement(true)
        setAccessibilityRole(.group)
        updateAppearance()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        updateAppearance()
    }

    func configure(title: String, value: String, detail: String, secondary: String) {
        titleLabel.stringValue = title.uppercased()
        valueLabel.stringValue = value
        detailLabel.stringValue = detail
        secondaryLabel.stringValue = secondary
        setAccessibilityLabel(title)
        var parts = [value, detail, secondary].filter { !$0.isEmpty }
        parts.insert(title, at: 0)
        setAccessibilityValue(parts.joined(separator: ", "))
    }

    private func updateAppearance() {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            layer?.backgroundColor = PaletteTheme.cardBackground.cgColor
            layer?.borderColor = PaletteTheme.border.cgColor
        }
    }
}

/// One active alert banner (warning or critical).
final class MonitorAlertBannerView: NSView {
    init(alert: MonitorAlert) {
        super.init(frame: .zero)
        translatesAutoresizingMaskIntoConstraints = false
        wantsLayer = true
        layer?.cornerRadius = 10
        layer?.borderWidth = 1
        let critical = alert.severity == "critical"
        effectiveAppearance.performAsCurrentDrawingAppearance {
            layer?.backgroundColor = (critical ? PaletteTheme.dangerBackground : PaletteTheme.warningBackground).cgColor
            layer?.borderColor = (critical ? PaletteTheme.dangerBorder : PaletteTheme.warningBorder).cgColor
        }

        let icon = NSImageView()
        icon.translatesAutoresizingMaskIntoConstraints = false
        icon.image = NSImage(systemSymbolName: "exclamationmark.triangle.fill", accessibilityDescription: nil)
        icon.contentTintColor = critical ? PaletteTheme.danger : PaletteTheme.warning
        icon.imageScaling = .scaleProportionallyUpOrDown

        let titleLabel = NSTextField(labelWithString: alert.title)
        titleLabel.font = PaletteTheme.font(13, weight: .semibold)
        titleLabel.textColor = PaletteTheme.primaryText
        titleLabel.lineBreakMode = .byTruncatingTail
        titleLabel.maximumNumberOfLines = 1

        let detailLabel = NSTextField(labelWithString: alert.detail)
        detailLabel.font = PaletteTheme.font(11.5, weight: .regular)
        detailLabel.textColor = PaletteTheme.secondaryText
        detailLabel.lineBreakMode = .byTruncatingTail
        detailLabel.maximumNumberOfLines = 1

        let textStack = NSStackView(views: [titleLabel, detailLabel])
        textStack.orientation = .vertical
        textStack.alignment = .leading
        textStack.spacing = 1
        textStack.translatesAutoresizingMaskIntoConstraints = false

        addSubview(icon)
        addSubview(textStack)
        NSLayoutConstraint.activate([
            icon.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 12),
            icon.centerYAnchor.constraint(equalTo: centerYAnchor),
            icon.widthAnchor.constraint(equalToConstant: 15),
            icon.heightAnchor.constraint(equalToConstant: 15),
            textStack.leadingAnchor.constraint(equalTo: icon.trailingAnchor, constant: 10),
            textStack.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -12),
            textStack.topAnchor.constraint(equalTo: topAnchor, constant: 8),
            textStack.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -8),
        ])
        setAccessibilityElement(true)
        setAccessibilityRole(.group)
        setAccessibilityLabel("Alert: \(alert.title)")
        setAccessibilityValue(alert.detail)
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }
}

/// One plotted line on a `MetricGraphView`.
struct MonitorGraphSeries {
    let values: [Double?]
    let color: NSColor
}

/// Line graph card with title, current value, range summary and a bounded
/// series from `MetricHistory`. Missing samples leave gaps instead of zeros.
final class MetricGraphView: NSView {
    private let titleLabel = NSTextField(labelWithString: "")
    private let valueLabel = NSTextField(labelWithString: "")
    private let rangeLabel = NSTextField(labelWithString: "")
    private let canvas = GraphCanvasView()

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        translatesAutoresizingMaskIntoConstraints = false
        wantsLayer = true
        layer?.cornerRadius = 12
        layer?.borderWidth = 1

        titleLabel.font = PaletteTheme.font(10.5, weight: .semibold)
        titleLabel.textColor = PaletteTheme.secondaryText
        titleLabel.lineBreakMode = .byTruncatingTail
        titleLabel.maximumNumberOfLines = 1
        titleLabel.translatesAutoresizingMaskIntoConstraints = false

        valueLabel.font = PaletteTheme.monospacedFont(12, weight: .semibold)
        valueLabel.textColor = PaletteTheme.primaryText
        valueLabel.alignment = .right
        valueLabel.lineBreakMode = .byTruncatingTail
        valueLabel.maximumNumberOfLines = 1
        valueLabel.translatesAutoresizingMaskIntoConstraints = false

        rangeLabel.font = PaletteTheme.font(10.5, weight: .regular)
        rangeLabel.textColor = PaletteTheme.secondaryText
        rangeLabel.lineBreakMode = .byTruncatingTail
        rangeLabel.maximumNumberOfLines = 1
        rangeLabel.translatesAutoresizingMaskIntoConstraints = false

        canvas.translatesAutoresizingMaskIntoConstraints = false
        addSubview(titleLabel)
        addSubview(valueLabel)
        addSubview(rangeLabel)
        addSubview(canvas)

        NSLayoutConstraint.activate([
            heightAnchor.constraint(equalToConstant: 138),
            titleLabel.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 14),
            titleLabel.topAnchor.constraint(equalTo: topAnchor, constant: 11),
            valueLabel.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -14),
            valueLabel.centerYAnchor.constraint(equalTo: titleLabel.centerYAnchor),
            valueLabel.leadingAnchor.constraint(greaterThanOrEqualTo: titleLabel.trailingAnchor, constant: 8),
            rangeLabel.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 14),
            rangeLabel.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -14),
            rangeLabel.topAnchor.constraint(equalTo: titleLabel.bottomAnchor, constant: 2),
            canvas.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 12),
            canvas.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -12),
            canvas.topAnchor.constraint(equalTo: rangeLabel.bottomAnchor, constant: 6),
            canvas.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -10),
        ])

        setAccessibilityElement(true)
        setAccessibilityRole(.group)
        updateAppearance()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        updateAppearance()
        canvas.needsDisplay = true
    }

    func configure(
        title: String,
        currentText: String,
        series: [MonitorGraphSeries],
        rangeText: String,
        fixedMax: Double?
    ) {
        titleLabel.stringValue = title.uppercased()
        valueLabel.stringValue = currentText
        rangeLabel.stringValue = rangeText
        canvas.series = series
        canvas.fixedMax = fixedMax
        canvas.needsDisplay = true
        setAccessibilityLabel("\(title) history")
        setAccessibilityValue("\(currentText). \(rangeText)")
    }

    private func updateAppearance() {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            layer?.backgroundColor = PaletteTheme.cardBackground.cgColor
            layer?.borderColor = PaletteTheme.border.cgColor
        }
    }
}

/// CoreGraphics line chart canvas. Values are optional so missing sensors
/// render as gaps rather than misleading zero readings.
final class GraphCanvasView: NSView {
    var series: [MonitorGraphSeries] = []
    var fixedMax: Double?

    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        guard let context = NSGraphicsContext.current?.cgContext else { return }
        let bounds = self.bounds
        guard bounds.width > 2, bounds.height > 2 else { return }

        effectiveAppearance.performAsCurrentDrawingAppearance {
            // Baseline grid (quartiles).
            context.setStrokeColor(PaletteTheme.graphGrid.cgColor)
            context.setLineWidth(1)
            for step in 1...3 {
                let y = bounds.minY + bounds.height * CGFloat(step) / 4.0
                context.move(to: CGPoint(x: bounds.minX, y: y))
                context.addLine(to: CGPoint(x: bounds.maxX, y: y))
            }
            context.strokePath()

            // Bottom axis.
            context.setStrokeColor(PaletteTheme.divider.cgColor)
            context.move(to: CGPoint(x: bounds.minX, y: bounds.minY + 0.5))
            context.addLine(to: CGPoint(x: bounds.maxX, y: bounds.minY + 0.5))
            context.strokePath()

            let allValues = series.flatMap { $0.values.compactMap { $0 } }
            let maxValue: Double
            if let fixedMax = fixedMax, fixedMax > 0 {
                maxValue = fixedMax
            } else {
                maxValue = max(1.0, (allValues.max() ?? 1.0) * 1.15)
            }
            let pointCount = series.map { $0.values.count }.max() ?? 0
            guard pointCount > 0 else { return }

            for line in series {
                let values = line.values
                guard !values.isEmpty else { continue }
                let denominator = CGFloat(max(1, values.count - 1))
                func point(at index: Int, value: Double) -> CGPoint {
                    let x = bounds.minX + CGFloat(index) / denominator * bounds.width
                    let normalized = CGFloat(min(max(value, 0), maxValue) / maxValue)
                    let y = bounds.minY + normalized * bounds.height
                    return CGPoint(x: x, y: y)
                }

                // Soft fill under the primary series (lavender wash).
                if series.count == 1 {
                    var index = 0
                    while index < values.count {
                        guard let first = values[index] else {
                            index += 1
                            continue
                        }
                        var run: [CGPoint] = [point(at: index, value: first)]
                        var cursor = index + 1
                        while cursor < values.count, let value = values[cursor] {
                            run.append(point(at: cursor, value: value))
                            cursor += 1
                        }
                        if run.count > 1 {
                            context.beginPath()
                            context.move(to: CGPoint(x: run[0].x, y: bounds.minY))
                            for p in run {
                                context.addLine(to: p)
                            }
                            context.addLine(to: CGPoint(x: run[run.count - 1].x, y: bounds.minY))
                            context.closePath()
                            context.setFillColor(PaletteTheme.graphFill.cgColor)
                            context.fillPath()
                        }
                        index = cursor
                    }
                }

                // Line path with gaps for unavailable samples.
                context.setStrokeColor(line.color.cgColor)
                context.setLineWidth(1.6)
                context.setLineJoin(.round)
                context.setLineCap(.round)
                context.beginPath()
                var drawing = false
                var singlePoint: CGPoint?
                for (index, value) in values.enumerated() {
                    guard let value = value else {
                        drawing = false
                        continue
                    }
                    let p = point(at: index, value: value)
                    singlePoint = p
                    if drawing {
                        context.addLine(to: p)
                    } else {
                        context.move(to: p)
                        drawing = true
                    }
                }
                context.strokePath()

                // A single sample still shows a visible dot.
                if values.compactMap({ $0 }).count == 1, let p = singlePoint {
                    context.setFillColor(line.color.cgColor)
                    context.fillEllipse(in: CGRect(x: p.x - 2.5, y: p.y - 2.5, width: 5, height: 5))
                }
            }
        }
    }
}

/// Status pill in the dashboard header ("Online", "Offline", "Checking…").
final class MonitorStatusPillView: NSView {
    private let label = NSTextField(labelWithString: "")

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        translatesAutoresizingMaskIntoConstraints = false
        wantsLayer = true
        layer?.cornerRadius = 8
        layer?.borderWidth = 1

        label.font = PaletteTheme.font(11, weight: .semibold)
        label.setContentCompressionResistancePriority(.required, for: .horizontal)
        label.translatesAutoresizingMaskIntoConstraints = false
        label.lineBreakMode = .byTruncatingTail
        label.maximumNumberOfLines = 1
        addSubview(label)
        NSLayoutConstraint.activate([
            label.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 9),
            label.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -9),
            label.centerYAnchor.constraint(equalTo: centerYAnchor),
            heightAnchor.constraint(equalToConstant: 23),
        ])
        setAccessibilityElement(true)
        setAccessibilityRole(.staticText)
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    func configure(text: String, color: NSColor) {
        label.stringValue = text
        label.textColor = color
        effectiveAppearance.performAsCurrentDrawingAppearance {
            layer?.backgroundColor = PaletteTheme.badgeBackground.cgColor
            layer?.borderColor = PaletteTheme.badgeBorder.cgColor
        }
        setAccessibilityLabel(text)
    }
}

/// Compact top-process row with fixed columns (name, PID, CPU, memory).
final class MonitorProcessRowView: NSView {
    init(process: ProcessMetrics) {
        super.init(frame: .zero)
        translatesAutoresizingMaskIntoConstraints = false
        let nameLabel = NSTextField(labelWithString: process.name)
        nameLabel.font = PaletteTheme.font(12, weight: .medium)
        nameLabel.textColor = PaletteTheme.primaryText
        nameLabel.lineBreakMode = .byTruncatingTail
        nameLabel.maximumNumberOfLines = 1

        let pidLabel = NSTextField(labelWithString: "PID \(process.pid)")
        pidLabel.font = PaletteTheme.monospacedFont(11, weight: .regular)
        pidLabel.textColor = PaletteTheme.secondaryText
        pidLabel.alignment = .right

        let cpuLabel = NSTextField(labelWithString: MonitorFormat.percent(process.cpuPercent, fractionDigits: 0))
        cpuLabel.font = PaletteTheme.monospacedFont(11.5, weight: .semibold)
        cpuLabel.textColor = PaletteTheme.primaryText
        cpuLabel.alignment = .right

        let memoryLabel = NSTextField(labelWithString: MonitorFormat.percent(process.memoryPercent, fractionDigits: 1))
        memoryLabel.font = PaletteTheme.monospacedFont(11.5, weight: .regular)
        memoryLabel.textColor = PaletteTheme.secondaryText
        memoryLabel.alignment = .right

        for label in [nameLabel, pidLabel, cpuLabel, memoryLabel] {
            label.translatesAutoresizingMaskIntoConstraints = false
            addSubview(label)
        }
        NSLayoutConstraint.activate([
            heightAnchor.constraint(equalToConstant: 24),
            nameLabel.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 2),
            nameLabel.centerYAnchor.constraint(equalTo: centerYAnchor),
            pidLabel.trailingAnchor.constraint(equalTo: cpuLabel.leadingAnchor, constant: -14),
            pidLabel.centerYAnchor.constraint(equalTo: centerYAnchor),
            pidLabel.widthAnchor.constraint(equalToConstant: 86),
            cpuLabel.trailingAnchor.constraint(equalTo: memoryLabel.leadingAnchor, constant: -18),
            cpuLabel.centerYAnchor.constraint(equalTo: centerYAnchor),
            cpuLabel.widthAnchor.constraint(equalToConstant: 54),
            memoryLabel.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -4),
            memoryLabel.centerYAnchor.constraint(equalTo: centerYAnchor),
            memoryLabel.widthAnchor.constraint(equalToConstant: 58),
            nameLabel.trailingAnchor.constraint(lessThanOrEqualTo: pidLabel.leadingAnchor, constant: -10),
        ])
        setAccessibilityElement(true)
        setAccessibilityRole(.staticText)
        setAccessibilityLabel("\(process.name), PID \(process.pid)")
        setAccessibilityValue(
            "CPU \(MonitorFormat.percent(process.cpuPercent, fractionDigits: 1)), memory \(MonitorFormat.percent(process.memoryPercent, fractionDigits: 1)), \(MonitorFormat.bytes(process.rssBytes)) RSS"
        )
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }
}
