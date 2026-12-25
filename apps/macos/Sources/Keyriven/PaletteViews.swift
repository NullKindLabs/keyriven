import AppKit
import KeyrivenBridge

/// Borderless panel that can become key even though it has no title bar.
final class PaletteWindow: NSWindow {
    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { true }
}

/// Rounded translucent background with an appearance-aware hairline border.
final class PaletteBackgroundView: NSVisualEffectView {
    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        material = .popover
        blendingMode = .behindWindow
        state = .active
        wantsLayer = true
        layer?.cornerRadius = PaletteTheme.cornerRadius
        layer?.masksToBounds = true
        layer?.borderWidth = 1
        updateColors()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        updateColors()
    }

    private func updateColors() {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            layer?.borderColor = PaletteTheme.border.cgColor
        }
    }
}

/// Thin divider that follows light/dark appearance.
final class HairlineView: NSView {
    private let color: NSColor

    init(color: NSColor) {
        self.color = color
        super.init(frame: .zero)
        translatesAutoresizingMaskIntoConstraints = false
        wantsLayer = true
        updateColors()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        updateColors()
    }

    private func updateColors() {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            layer?.backgroundColor = color.cgColor
        }
    }
}

/// Small lavender shortcut pill shown at the trailing edge of the footer.
final class BadgeView: NSView {
    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        translatesAutoresizingMaskIntoConstraints = false
        wantsLayer = true
        layer?.cornerRadius = 7
        layer?.borderWidth = 1
        updateColors()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        updateColors()
    }

    private func updateColors() {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            layer?.backgroundColor = PaletteTheme.badgeBackground.cgColor
            layer?.borderColor = PaletteTheme.badgeBorder.cgColor
        }
    }
}

/// Search input with navigation fallbacks when it is not first responder.
final class PaletteSearchField: NSTextField {
    var onNavigate: ((Int) -> Void)?
    var onActivate: (() -> Void)?

    override func keyDown(with event: NSEvent) {
        switch event.keyCode {
        case 125:
            onNavigate?(1)
        case 126:
            onNavigate?(-1)
        case 36, 76:
            onActivate?()
        default:
            super.keyDown(with: event)
        }
    }
}

/// One of six fixed-height result rows. Selection is a single soft lavender
/// fill with a slim leading accent; there is no hover or fake control state.
final class ResultRowView: NSView {
    private let selectionBackground = NSView()
    private let accentBar = NSView()
    private let iconView = NSImageView()
    private let titleLabel = NSTextField(labelWithString: "")
    private let subtitleLabel = NSTextField(labelWithString: "")

    private(set) var result: CoreResult?
    private var isSelectedRow = false
    var onActivate: ((CoreResult) -> Void)?

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        translatesAutoresizingMaskIntoConstraints = false
        wantsLayer = true
        build()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    private func build() {
        selectionBackground.translatesAutoresizingMaskIntoConstraints = false
        selectionBackground.wantsLayer = true
        selectionBackground.layer?.cornerRadius = 10
        selectionBackground.layer?.backgroundColor = NSColor.clear.cgColor
        addSubview(selectionBackground)

        accentBar.translatesAutoresizingMaskIntoConstraints = false
        accentBar.wantsLayer = true
        accentBar.layer?.cornerRadius = 1.5
        accentBar.isHidden = true
        addSubview(accentBar)

        iconView.translatesAutoresizingMaskIntoConstraints = false
        iconView.imageScaling = .scaleProportionallyUpOrDown
        iconView.imageAlignment = .alignCenter
        addSubview(iconView)

        titleLabel.translatesAutoresizingMaskIntoConstraints = false
        titleLabel.font = PaletteTheme.font(14, weight: .medium)
        titleLabel.textColor = PaletteTheme.primaryText
        titleLabel.lineBreakMode = .byTruncatingTail
        titleLabel.maximumNumberOfLines = 1
        titleLabel.cell?.truncatesLastVisibleLine = true
        titleLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        addSubview(titleLabel)

        subtitleLabel.translatesAutoresizingMaskIntoConstraints = false
        subtitleLabel.font = PaletteTheme.font(11.5, weight: .regular)
        subtitleLabel.textColor = PaletteTheme.secondaryText
        subtitleLabel.lineBreakMode = .byTruncatingTail
        subtitleLabel.maximumNumberOfLines = 1
        subtitleLabel.cell?.truncatesLastVisibleLine = true
        subtitleLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        addSubview(subtitleLabel)

        NSLayoutConstraint.activate([
            selectionBackground.leadingAnchor.constraint(equalTo: leadingAnchor, constant: PaletteTheme.horizontalRowInset),
            selectionBackground.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -PaletteTheme.horizontalRowInset),
            selectionBackground.topAnchor.constraint(equalTo: topAnchor, constant: 2),
            selectionBackground.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -2),

            accentBar.leadingAnchor.constraint(equalTo: leadingAnchor, constant: PaletteTheme.horizontalRowInset + 4),
            accentBar.widthAnchor.constraint(equalToConstant: 3),
            accentBar.topAnchor.constraint(equalTo: topAnchor, constant: 15),
            accentBar.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -15),

            iconView.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 25),
            iconView.centerYAnchor.constraint(equalTo: centerYAnchor),
            iconView.widthAnchor.constraint(equalToConstant: 32),
            iconView.heightAnchor.constraint(equalToConstant: 32),

            titleLabel.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 67),
            titleLabel.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -18),
            titleLabel.topAnchor.constraint(equalTo: topAnchor, constant: 10),

            subtitleLabel.leadingAnchor.constraint(equalTo: titleLabel.leadingAnchor),
            subtitleLabel.trailingAnchor.constraint(equalTo: titleLabel.trailingAnchor),
            subtitleLabel.topAnchor.constraint(equalTo: titleLabel.bottomAnchor, constant: 1),
        ])
    }

    func configure(with result: CoreResult?, icon: NSImage?, selected: Bool) {
        self.result = result
        guard let result = result else {
            isSelectedRow = false
            titleLabel.isHidden = true
            subtitleLabel.isHidden = true
            iconView.isHidden = true
            accentBar.isHidden = true
            selectionBackground.layer?.backgroundColor = NSColor.clear.cgColor
            setAccessibilityElement(false)
            return
        }

        titleLabel.isHidden = false
        titleLabel.stringValue = result.title
        subtitleLabel.isHidden = result.subtitle.isEmpty
        subtitleLabel.stringValue = result.subtitle
        iconView.isHidden = icon == nil
        iconView.image = icon
        isSelectedRow = selected && result.actionable
        accentBar.isHidden = !isSelectedRow

        let isSymbol = result.resultKind == .calculator || result.resultKind == .ai
            || result.resultKind == .hint || result.resultKind == .snippet
            || result.resultKind == .quicklink || result.resultKind == .clipboard
            || result.resultKind == .command
            || result.iconRef == NativeApp.monitorCommandIconRef
        iconView.contentTintColor = isSymbol ? PaletteTheme.accent : nil
        let accessibleLabel = result.subtitle.isEmpty
            ? result.title
            : "\(result.title), \(result.subtitle)"
        setAccessibilityElement(true)
        setAccessibilityRole(result.actionable ? .button : .staticText)
        setAccessibilityLabel(accessibleLabel)
        setAccessibilityHelp(Self.helpText(for: result))
        setAccessibilityEnabled(result.actionable)
        applyColors()
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        applyColors()
    }

    private func applyColors() {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            selectionBackground.layer?.backgroundColor = (isSelectedRow
                ? PaletteTheme.selectionBackground
                : NSColor.clear).cgColor
            accentBar.layer?.backgroundColor = PaletteTheme.accent.cgColor
            if result != nil {
                titleLabel.textColor = PaletteTheme.primaryText
                subtitleLabel.textColor = PaletteTheme.secondaryText
                let isSymbol = result?.resultKind == .calculator || result?.resultKind == .ai
                    || result?.resultKind == .hint || result?.resultKind == .snippet
                    || result?.resultKind == .quicklink || result?.resultKind == .clipboard
                    || result?.resultKind == .command
                    || result?.iconRef == NativeApp.monitorCommandIconRef
                iconView.contentTintColor = isSymbol ? PaletteTheme.accent : nil
            }
        }
    }

    override func mouseUp(with event: NSEvent) {
        guard let result = result, result.actionable else { return }
        onActivate?(result)
    }

    override func acceptsFirstMouse(for event: NSEvent?) -> Bool {
        true
    }

    override func accessibilityPerformPress() -> Bool {
        guard let result = result, result.actionable else { return false }
        onActivate?(result)
        return true
    }

    private static func helpText(for result: CoreResult) -> String? {
        guard result.actionable else { return nil }
        if result.isMonitorCommand {
            return "Press Return to open Keyriven Monitor."
        }
        switch result.resultAction {
        case .launchApp:
            return "Press Return to open this application."
        case .openFile:
            return "Press Return to open this file."
        case .openUrl:
            return "Press Return to open this link."
        case .openCommand:
            return "Press Return to open this command."
        case .focusWindow:
            return "Press Return to focus this window."
        case .askAi:
            return "Press Return to ask your configured AI provider."
        case .copy:
            return "Press Return to copy this result."
        case .none:
            return nil
        }
    }
}
