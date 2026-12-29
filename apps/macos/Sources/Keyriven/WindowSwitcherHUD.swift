import AppKit
import KeyrivenBridge

enum SwitcherLayoutMode: String, Equatable {
    case grid
    case strip
    case list

    init(raw: String?) {
        switch (raw ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "strip": self = .strip
        case "list": self = .list
        default: self = .grid
        }
    }
}

/// Pure, unit-testable layout & navigation math for grid, strip, and list layouts.
struct SwitcherLayoutMetrics: Equatable {
    let mode: SwitcherLayoutMode
    let columns: Int
    let rows: Int
    let cardSize: CGSize
    let panelSize: CGSize
}

enum SwitcherLayoutCalculator {
    static let spacing: CGFloat = 10
    static let horizontalPadding: CGFloat = 16
    static let topPadding: CGFloat = 14
    static let bottomHintHeight: CGFloat = 32

    static func metrics(
        mode: SwitcherLayoutMode,
        itemCount: Int,
        availableSize: CGSize
    ) -> SwitcherLayoutMetrics {
        let count = max(1, itemCount)
        let maxWidth = max(420, availableSize.width * 0.88)
        let maxHeight = max(220, availableSize.height * 0.78)

        switch mode {
        case .list:
            let cardW = min(640, maxWidth - horizontalPadding * 2)
            let cardH: CGFloat = 48
            let visibleRows = min(count, max(1, Int((maxHeight - topPadding - bottomHintHeight) / (cardH + spacing))))
            let panelW = cardW + horizontalPadding * 2
            let panelH = min(maxHeight, CGFloat(visibleRows) * cardH + CGFloat(max(0, visibleRows - 1)) * spacing + topPadding + bottomHintHeight)
            return SwitcherLayoutMetrics(
                mode: .list,
                columns: 1,
                rows: count,
                cardSize: CGSize(width: cardW, height: cardH),
                panelSize: CGSize(width: panelW, height: panelH)
            )

        case .strip:
            let cardW: CGFloat = 204
            let cardH: CGFloat = 166
            let fitCols = max(1, Int((maxWidth - horizontalPadding * 2 + spacing) / (cardW + spacing)))
            let visibleCols = min(count, fitCols)
            let panelW = min(maxWidth, CGFloat(visibleCols) * cardW + CGFloat(max(0, visibleCols - 1)) * spacing + horizontalPadding * 2)
            let panelH = cardH + topPadding + bottomHintHeight + 16
            return SwitcherLayoutMetrics(
                mode: .strip,
                columns: count,
                rows: 1,
                cardSize: CGSize(width: cardW, height: cardH),
                panelSize: CGSize(width: panelW, height: panelH)
            )

        case .grid:
            let cardW: CGFloat = 204
            let cardH: CGFloat = 166
            let maxCols = max(1, min(6, Int((maxWidth - horizontalPadding * 2 + spacing) / (cardW + spacing))))
            let idealCols = Int(ceil(sqrt(Double(count))))
            let cols = min(count, max(1, min(maxCols, max(idealCols, min(count, 4)))))
            let rows = Int(ceil(Double(count) / Double(cols)))
            let maxVisibleRows = max(1, Int((maxHeight - topPadding - bottomHintHeight) / (cardH + spacing)))
            let visibleRows = min(rows, maxVisibleRows)
            let panelW = min(maxWidth, CGFloat(cols) * cardW + CGFloat(max(0, cols - 1)) * spacing + horizontalPadding * 2)
            let panelH = min(maxHeight, CGFloat(visibleRows) * cardH + CGFloat(max(0, visibleRows - 1)) * spacing + topPadding + bottomHintHeight + 12)
            return SwitcherLayoutMetrics(
                mode: .grid,
                columns: cols,
                rows: rows,
                cardSize: CGSize(width: cardW, height: cardH),
                panelSize: CGSize(width: panelW, height: panelH)
            )
        }
    }

    static func nextIndex(
        current: Int,
        count: Int,
        columns: Int,
        direction: String
    ) -> Int {
        guard count > 0 else { return 0 }
        let cur = max(0, min(current, count - 1))
        let cols = max(1, min(columns, count))
        switch direction.lowercased() {
        case "left":
            return (cur + count - 1) % count
        case "right":
            return (cur + 1) % count
        case "up":
            if cur >= cols { return cur - cols }
            let col = cur % cols
            let lastRowStart = ((count - 1) / cols) * cols
            let candidate = lastRowStart + col
            if candidate < count { return candidate }
            return lastRowStart >= cols ? (lastRowStart - cols) + col : count - 1
        case "down":
            return (cur + cols < count) ? (cur + cols) : (cur % cols)
        default:
            return cur
        }
    }
}

/// Floating nonactivating AltTab-style switcher HUD supporting Grid, Strip, and List
/// layouts with smooth scrolling for >8 windows, live per-window thumbnails,
/// display badges, hover/click activation, and delayed show to prevent flashes.
final class WindowSwitcherHUD {
    var onSelectWindow: ((String) -> Void)?
    var onCloseWindow: ((String) -> Void)?
    var onMinimizeWindow: ((String) -> Void)?

    private let panel: NSPanel
    private let scrollView = NSScrollView()
    private let documentView = NSView()
    private let hintLabel = NSTextField(labelWithString: "Release modifier to activate · Shift reverses · Arrows navigate · Esc cancels")
    private var cardsByWindowId: [String: WindowSwitcherCardView] = [:]
    private var orderedCards: [WindowSwitcherCardView] = []
    private var currentColumns: Int = 1
    private var pendingShowWorkItem: DispatchWorkItem?
    private var isShown = false

    var columnCount: Int { currentColumns }

    init() {
        let panel = NSPanel(
            contentRect: NSRect(x: 0, y: 0, width: 640, height: 220),
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: false
        )
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = true
        panel.level = .floating
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .transient, .ignoresCycle]

        let bg = PaletteBackgroundView(frame: NSRect(x: 0, y: 0, width: 640, height: 220))
        panel.contentView = bg

        scrollView.translatesAutoresizingMaskIntoConstraints = false
        scrollView.drawsBackground = false
        scrollView.borderType = .noBorder
        scrollView.hasVerticalScroller = true
        scrollView.hasHorizontalScroller = true
        scrollView.autohidesScrollers = true
        scrollView.documentView = documentView
        bg.addSubview(scrollView)

        hintLabel.translatesAutoresizingMaskIntoConstraints = false
        hintLabel.font = PaletteTheme.font(11, weight: .medium)
        hintLabel.textColor = PaletteTheme.secondaryText
        hintLabel.alignment = .center
        bg.addSubview(hintLabel)

        NSLayoutConstraint.activate([
            scrollView.topAnchor.constraint(equalTo: bg.topAnchor, constant: 12),
            scrollView.leadingAnchor.constraint(equalTo: bg.leadingAnchor, constant: 12),
            scrollView.trailingAnchor.constraint(equalTo: bg.trailingAnchor, constant: -12),
            scrollView.bottomAnchor.constraint(equalTo: hintLabel.topAnchor, constant: -8),

            hintLabel.leadingAnchor.constraint(equalTo: bg.leadingAnchor, constant: 14),
            hintLabel.trailingAnchor.constraint(equalTo: bg.trailingAnchor, constant: -14),
            hintLabel.bottomAnchor.constraint(equalTo: bg.bottomAnchor, constant: -10),
        ])
        self.panel = panel
    }

    func show(
        view: CoreSwitcherView,
        layoutMode: SwitcherLayoutMode,
        showDisplayBadges: Bool,
        monitorCount: Int,
        showDelayMs: UInt32,
        thumbnails: [String: NSImage],
        appIcons: [String: NSImage]
    ) {
        let mouse = NSEvent.mouseLocation
        let screen = NSScreen.screens.first { NSMouseInRect(mouse, $0.frame, false) } ?? NSScreen.main ?? NSScreen.screens.first
        let available = screen?.visibleFrame.size ?? CGSize(width: 1280, height: 800)
        let metrics = SwitcherLayoutCalculator.metrics(
            mode: layoutMode,
            itemCount: view.items.count,
            availableSize: available
        )
        currentColumns = metrics.columns

        rebuildCards(
            view: view,
            metrics: metrics,
            showDisplayBadge: showDisplayBadges && monitorCount > 1,
            thumbnails: thumbnails,
            appIcons: appIcons
        )

        if let screen = screen {
            let visible = screen.visibleFrame
            let frame = NSRect(
                x: visible.midX - metrics.panelSize.width / 2,
                y: visible.midY - metrics.panelSize.height / 2,
                width: metrics.panelSize.width,
                height: metrics.panelSize.height
            )
            panel.setFrame(frame, display: true)
        }

        scrollToSelected(index: view.selectedIndex, metrics: metrics)

        if isShown || showDelayMs == 0 {
            pendingShowWorkItem?.cancel()
            pendingShowWorkItem = nil
            panel.orderFrontRegardless()
            isShown = true
        } else if pendingShowWorkItem == nil {
            let item = DispatchWorkItem { [weak self] in
                guard let self = self else { return }
                self.pendingShowWorkItem = nil
                self.panel.orderFrontRegardless()
                self.isShown = true
            }
            pendingShowWorkItem = item
            DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(Int(showDelayMs)), execute: item)
        }
    }

    func updateThumbnail(_ image: NSImage, forWindowId windowId: String) {
        cardsByWindowId[windowId]?.setThumbnail(image)
    }

    func hide() {
        clearAndHide()
    }

    /// Cancels any delayed presentation, clears all thumbnails, icons, and titles
    /// from card views, and immediately hides the floating panel.
    func clearAndHide() {
        pendingShowWorkItem?.cancel()
        pendingShowWorkItem = nil
        isShown = false
        for card in orderedCards {
            card.clearContents()
            card.removeFromSuperview()
        }
        documentView.subviews.forEach { $0.removeFromSuperview() }
        cardsByWindowId.removeAll()
        orderedCards.removeAll()
        panel.orderOut(nil)
    }

    private func rebuildCards(
        view: CoreSwitcherView,
        metrics: SwitcherLayoutMetrics,
        showDisplayBadge: Bool,
        thumbnails: [String: NSImage],
        appIcons: [String: NSImage]
    ) {
        documentView.subviews.forEach { $0.removeFromSuperview() }
        cardsByWindowId.removeAll()
        orderedCards.removeAll()

        let sp = SwitcherLayoutCalculator.spacing
        let contentW: CGFloat
        let contentH: CGFloat
        if metrics.mode == .strip {
            contentW = CGFloat(max(1, view.items.count)) * metrics.cardSize.width + CGFloat(max(0, view.items.count - 1)) * sp
            contentH = metrics.cardSize.height
        } else {
            let cols = max(1, metrics.columns)
            let rows = max(1, Int(ceil(Double(view.items.count) / Double(cols))))
            contentW = CGFloat(cols) * metrics.cardSize.width + CGFloat(max(0, cols - 1)) * sp
            contentH = CGFloat(rows) * metrics.cardSize.height + CGFloat(max(0, rows - 1)) * sp
        }
        documentView.frame = NSRect(x: 0, y: 0, width: max(contentW, 1), height: max(contentH, 1))

        let fallbackIcon = NSWorkspace.shared.icon(for: .applicationBundle)
        for (idx, item) in view.items.enumerated() {
            let card = WindowSwitcherCardView(
                window: item,
                appIcon: appIcons[item.id] ?? fallbackIcon,
                thumbnail: thumbnails[item.id],
                selected: idx == view.selectedIndex,
                showDisplayBadge: showDisplayBadge,
                layoutMode: metrics.mode
            )
            card.onSelect = { [weak self] id in self?.onSelectWindow?(id) }
            card.onClose = { [weak self] id in self?.onCloseWindow?(id) }
            card.onMinimize = { [weak self] id in self?.onMinimizeWindow?(id) }

            let col = metrics.mode == .strip ? idx : (idx % max(1, metrics.columns))
            let row = metrics.mode == .strip ? 0 : (idx / max(1, metrics.columns))
            let x = CGFloat(col) * (metrics.cardSize.width + sp)
            // Place row 0 at top of documentView (non-flipped AppKit coordinates).
            let y = contentH - CGFloat(row + 1) * metrics.cardSize.height - CGFloat(row) * sp
            card.frame = NSRect(x: x, y: y, width: metrics.cardSize.width, height: metrics.cardSize.height)
            card.translatesAutoresizingMaskIntoConstraints = true
            documentView.addSubview(card)
            cardsByWindowId[item.id] = card
            orderedCards.append(card)
        }
    }

    private func scrollToSelected(index: Int, metrics: SwitcherLayoutMetrics) {
        guard index >= 0, index < orderedCards.count else { return }
        let card = orderedCards[index]
        documentView.scrollToVisible(card.frame.insetBy(dx: -8, dy: -8))
    }
}
