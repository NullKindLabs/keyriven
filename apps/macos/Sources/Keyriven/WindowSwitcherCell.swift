import AppKit
import KeyrivenBridge

/// Visual card representing one individual window inside `WindowSwitcherHUD`.
/// Supports real per-window thumbnail previews with crisp app-icon fallback,
/// display badges when multiple monitors are connected, state badges, hover
/// highlighting, click-to-activate, and subtle close/minimize buttons.
final class WindowSwitcherCardView: NSView {
    let windowId: String
    var onSelect: ((String) -> Void)?
    var onClose: ((String) -> Void)?
    var onMinimize: ((String) -> Void)?

    private let previewContainer = NSView()
    private let thumbnailView = NSImageView()
    private let iconBadgeView = NSImageView()
    private let titleLabel = NSTextField(labelWithString: "")
    private let subtitleLabel = NSTextField(labelWithString: "")
    private let badgeLabel = NSTextField(labelWithString: "")
    private let closeButton = NSButton(title: "×", target: nil, action: nil)
    private let minimizeButton = NSButton(title: "–", target: nil, action: nil)
    private var trackingAreaRef: NSTrackingArea?
    private var isSelected = false
    private var isHovered = false
    private let layoutMode: SwitcherLayoutMode

    init(
        window: CoreWindowInfo,
        appIcon: NSImage,
        thumbnail: NSImage?,
        selected: Bool,
        showDisplayBadge: Bool,
        layoutMode: SwitcherLayoutMode
    ) {
        self.windowId = window.id
        self.isSelected = selected
        self.layoutMode = layoutMode
        super.init(frame: .zero)
        translatesAutoresizingMaskIntoConstraints = false
        wantsLayer = true
        layer?.cornerRadius = 10

        previewContainer.translatesAutoresizingMaskIntoConstraints = false
        previewContainer.wantsLayer = true
        previewContainer.layer?.cornerRadius = 6
        previewContainer.layer?.masksToBounds = true
        previewContainer.layer?.backgroundColor = NSColor.black.withAlphaComponent(0.22).cgColor
        addSubview(previewContainer)

        thumbnailView.translatesAutoresizingMaskIntoConstraints = false
        thumbnailView.imageScaling = thumbnail != nil ? .scaleProportionallyUpOrDown : .scaleProportionallyDown
        thumbnailView.image = thumbnail ?? appIcon
        previewContainer.addSubview(thumbnailView)

        iconBadgeView.translatesAutoresizingMaskIntoConstraints = false
        iconBadgeView.imageScaling = .scaleProportionallyDown
        iconBadgeView.image = appIcon
        addSubview(iconBadgeView)

        let displayTitle = window.title.isEmpty
            ? (window.appName.isEmpty ? "Untitled window" : window.appName)
            : window.title
        titleLabel.translatesAutoresizingMaskIntoConstraints = false
        titleLabel.stringValue = displayTitle
        titleLabel.font = PaletteTheme.font(layoutMode == .list ? 13 : 12, weight: selected ? .semibold : .medium)
        titleLabel.textColor = PaletteTheme.primaryText
        titleLabel.lineBreakMode = .byTruncatingTail
        addSubview(titleLabel)

        var subParts: [String] = []
        if !window.appName.isEmpty { subParts.append(window.appName) }
        if showDisplayBadge, let dn = window.displayName, !dn.isEmpty {
            subParts.append(dn)
        }
        subtitleLabel.translatesAutoresizingMaskIntoConstraints = false
        subtitleLabel.stringValue = subParts.joined(separator: " · ")
        subtitleLabel.font = PaletteTheme.font(10.5)
        subtitleLabel.textColor = PaletteTheme.secondaryText
        subtitleLabel.lineBreakMode = .byTruncatingTail
        addSubview(subtitleLabel)

        var stateTags: [String] = []
        if window.minimized { stateTags.append("Min") }
        if window.hidden == true { stateTags.append("Hidden") }
        if window.fullscreen == true { stateTags.append("Full") }
        badgeLabel.translatesAutoresizingMaskIntoConstraints = false
        badgeLabel.stringValue = stateTags.joined(separator: " · ")
        badgeLabel.font = PaletteTheme.font(9.5, weight: .semibold)
        badgeLabel.textColor = PaletteTheme.accent
        badgeLabel.isHidden = stateTags.isEmpty
        addSubview(badgeLabel)

        closeButton.target = self
        closeButton.action = #selector(handleClose)
        closeButton.isBordered = false
        closeButton.translatesAutoresizingMaskIntoConstraints = false
        closeButton.font = NSFont.systemFont(ofSize: 13, weight: .bold)
        closeButton.contentTintColor = PaletteTheme.secondaryText
        closeButton.toolTip = "Close window"
        closeButton.isEnabled = window.closable
        addSubview(closeButton)

        minimizeButton.target = self
        minimizeButton.action = #selector(handleMinimize)
        minimizeButton.isBordered = false
        minimizeButton.translatesAutoresizingMaskIntoConstraints = false
        minimizeButton.font = NSFont.systemFont(ofSize: 13, weight: .bold)
        minimizeButton.contentTintColor = PaletteTheme.secondaryText
        minimizeButton.toolTip = "Minimize window"
        minimizeButton.isEnabled = window.minimizable
        addSubview(minimizeButton)

        layoutSubviews(mode: layoutMode)
        updateAppearance()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    func setThumbnail(_ image: NSImage) {
        thumbnailView.imageScaling = .scaleProportionallyUpOrDown
        thumbnailView.image = image
    }

    func clearContents() {
        thumbnailView.image = nil
        iconBadgeView.image = nil
        titleLabel.stringValue = ""
        subtitleLabel.stringValue = ""
        badgeLabel.stringValue = ""
    }

    func setSelected(_ selected: Bool) {
        isSelected = selected
        titleLabel.font = PaletteTheme.font(layoutMode == .list ? 13 : 12, weight: selected ? .semibold : .medium)
        updateAppearance()
    }

    private func layoutSubviews(mode: SwitcherLayoutMode) {
        if mode == .list {
            NSLayoutConstraint.activate([
                heightAnchor.constraint(equalToConstant: 48),
                previewContainer.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 10),
                previewContainer.centerYAnchor.constraint(equalTo: centerYAnchor),
                previewContainer.widthAnchor.constraint(equalToConstant: 52),
                previewContainer.heightAnchor.constraint(equalToConstant: 34),

                thumbnailView.topAnchor.constraint(equalTo: previewContainer.topAnchor),
                thumbnailView.leadingAnchor.constraint(equalTo: previewContainer.leadingAnchor),
                thumbnailView.trailingAnchor.constraint(equalTo: previewContainer.trailingAnchor),
                thumbnailView.bottomAnchor.constraint(equalTo: previewContainer.bottomAnchor),

                iconBadgeView.leadingAnchor.constraint(equalTo: previewContainer.trailingAnchor, constant: 10),
                iconBadgeView.centerYAnchor.constraint(equalTo: centerYAnchor),
                iconBadgeView.widthAnchor.constraint(equalToConstant: 20),
                iconBadgeView.heightAnchor.constraint(equalToConstant: 20),

                titleLabel.leadingAnchor.constraint(equalTo: iconBadgeView.trailingAnchor, constant: 8),
                titleLabel.topAnchor.constraint(equalTo: topAnchor, constant: 7),
                titleLabel.trailingAnchor.constraint(lessThanOrEqualTo: minimizeButton.leadingAnchor, constant: -6),

                subtitleLabel.leadingAnchor.constraint(equalTo: titleLabel.leadingAnchor),
                subtitleLabel.topAnchor.constraint(equalTo: titleLabel.bottomAnchor, constant: 1),
                subtitleLabel.trailingAnchor.constraint(lessThanOrEqualTo: badgeLabel.leadingAnchor, constant: -6),

                badgeLabel.trailingAnchor.constraint(equalTo: minimizeButton.leadingAnchor, constant: -6),
                badgeLabel.centerYAnchor.constraint(equalTo: subtitleLabel.centerYAnchor),

                closeButton.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -8),
                closeButton.centerYAnchor.constraint(equalTo: centerYAnchor),
                closeButton.widthAnchor.constraint(equalToConstant: 20),
                closeButton.heightAnchor.constraint(equalToConstant: 20),

                minimizeButton.trailingAnchor.constraint(equalTo: closeButton.leadingAnchor, constant: -2),
                minimizeButton.centerYAnchor.constraint(equalTo: centerYAnchor),
                minimizeButton.widthAnchor.constraint(equalToConstant: 20),
                minimizeButton.heightAnchor.constraint(equalToConstant: 20),
            ])
        } else {
            NSLayoutConstraint.activate([
                previewContainer.topAnchor.constraint(equalTo: topAnchor, constant: 8),
                previewContainer.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 8),
                previewContainer.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -8),
                previewContainer.heightAnchor.constraint(equalToConstant: 112),

                thumbnailView.topAnchor.constraint(equalTo: previewContainer.topAnchor),
                thumbnailView.leadingAnchor.constraint(equalTo: previewContainer.leadingAnchor),
                thumbnailView.trailingAnchor.constraint(equalTo: previewContainer.trailingAnchor),
                thumbnailView.bottomAnchor.constraint(equalTo: previewContainer.bottomAnchor),

                closeButton.topAnchor.constraint(equalTo: topAnchor, constant: 10),
                closeButton.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -10),
                closeButton.widthAnchor.constraint(equalToConstant: 20),
                closeButton.heightAnchor.constraint(equalToConstant: 20),

                minimizeButton.topAnchor.constraint(equalTo: topAnchor, constant: 10),
                minimizeButton.trailingAnchor.constraint(equalTo: closeButton.leadingAnchor, constant: -2),
                minimizeButton.widthAnchor.constraint(equalToConstant: 20),
                minimizeButton.heightAnchor.constraint(equalToConstant: 20),

                iconBadgeView.topAnchor.constraint(equalTo: previewContainer.bottomAnchor, constant: 8),
                iconBadgeView.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 8),
                iconBadgeView.widthAnchor.constraint(equalToConstant: 18),
                iconBadgeView.heightAnchor.constraint(equalToConstant: 18),

                titleLabel.centerYAnchor.constraint(equalTo: iconBadgeView.centerYAnchor),
                titleLabel.leadingAnchor.constraint(equalTo: iconBadgeView.trailingAnchor, constant: 6),
                titleLabel.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -8),

                subtitleLabel.topAnchor.constraint(equalTo: iconBadgeView.bottomAnchor, constant: 3),
                subtitleLabel.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 8),
                subtitleLabel.trailingAnchor.constraint(lessThanOrEqualTo: badgeLabel.leadingAnchor, constant: -6),
                subtitleLabel.bottomAnchor.constraint(lessThanOrEqualTo: bottomAnchor, constant: -7),

                badgeLabel.centerYAnchor.constraint(equalTo: subtitleLabel.centerYAnchor),
                badgeLabel.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -8),
            ])
        }
    }

    private func updateAppearance() {
        if isSelected {
            layer?.backgroundColor = PaletteTheme.selectionBackground.cgColor
            layer?.borderWidth = 2
            layer?.borderColor = PaletteTheme.accent.cgColor
        } else if isHovered {
            layer?.backgroundColor = NSColor.white.withAlphaComponent(0.08).cgColor
            layer?.borderWidth = 1
            layer?.borderColor = NSColor.white.withAlphaComponent(0.22).cgColor
        } else {
            layer?.backgroundColor = NSColor.white.withAlphaComponent(0.03).cgColor
            layer?.borderWidth = 1
            layer?.borderColor = NSColor.white.withAlphaComponent(0.08).cgColor
        }
        let showActions = isSelected || isHovered
        closeButton.isHidden = !showActions
        minimizeButton.isHidden = !showActions
    }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let existing = trackingAreaRef {
            removeTrackingArea(existing)
        }
        let area = NSTrackingArea(
            rect: bounds,
            options: [.mouseEnteredAndExited, .activeAlways, .inVisibleRect],
            owner: self,
            userInfo: nil
        )
        addTrackingArea(area)
        trackingAreaRef = area
    }

    override func mouseEntered(with event: NSEvent) {
        isHovered = true
        updateAppearance()
    }

    override func mouseExited(with event: NSEvent) {
        isHovered = false
        updateAppearance()
    }

    override func mouseUp(with event: NSEvent) {
        let loc = convert(event.locationInWindow, from: nil)
        if bounds.contains(loc) {
            onSelect?(windowId)
        }
    }

    @objc private func handleClose() {
        onClose?(windowId)
    }

    @objc private func handleMinimize() {
        onMinimize?(windowId)
    }
}
