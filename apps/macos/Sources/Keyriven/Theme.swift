import AppKit

/// Compact floating palette geometry and appearance tokens.
enum PaletteTheme {
    static let paletteSize = NSSize(width: 680, height: 424)
    static let cornerRadius: CGFloat = 18
    static let headerHeight: CGFloat = 64
    static let rowCount = 6
    static let rowHeight: CGFloat = 54
    static let footerHeight: CGFloat = 35
    static let horizontalRowInset: CGFloat = 8

    private static func rgb(_ red: CGFloat, _ green: CGFloat, _ blue: CGFloat, _ alpha: CGFloat = 1) -> NSColor {
        NSColor(srgbRed: red / 255.0, green: green / 255.0, blue: blue / 255.0, alpha: alpha)
    }

    private static func adaptive(light: NSColor, dark: NSColor) -> NSColor {
        NSColor(name: nil, dynamicProvider: { appearance in
            let match = appearance.bestMatch(from: [.darkAqua, .aqua])
            return match == .darkAqua ? dark : light
        })
    }

    static let primaryText = adaptive(light: rgb(27, 26, 33), dark: rgb(244, 242, 250))
    static let secondaryText = adaptive(light: rgb(104, 100, 116), dark: rgb(168, 164, 182))
    static let placeholderText = adaptive(light: rgb(142, 138, 154), dark: rgb(128, 124, 144))
    static let accent = adaptive(light: rgb(116, 98, 224), dark: rgb(169, 155, 248))
    static let accentText = adaptive(light: rgb(90, 74, 194), dark: rgb(202, 192, 255))
    static let selectionBackground = adaptive(
        light: rgb(116, 98, 224, 0.13),
        dark: rgb(169, 155, 248, 0.20)
    )
    static let selectionTextBackground = adaptive(
        light: rgb(116, 98, 224, 0.28),
        dark: rgb(169, 155, 248, 0.34)
    )
    static let border = adaptive(light: rgb(20, 18, 30, 0.10), dark: rgb(255, 255, 255, 0.13))
    static let divider = adaptive(light: rgb(20, 18, 30, 0.08), dark: rgb(255, 255, 255, 0.09))
    static let badgeBackground = adaptive(
        light: rgb(116, 98, 224, 0.10),
        dark: rgb(169, 155, 248, 0.14)
    )
    static let badgeBorder = adaptive(
        light: rgb(116, 98, 224, 0.26),
        dark: rgb(169, 155, 248, 0.30)
    )

    // Monitor dashboard tokens (same lavender system, plus semantic statuses).
    static let success = adaptive(light: rgb(34, 139, 94), dark: rgb(94, 214, 160))
    static let warning = adaptive(light: rgb(168, 104, 16), dark: rgb(247, 193, 104))
    static let danger = adaptive(light: rgb(196, 54, 69), dark: rgb(255, 128, 140))
    static let graphGrid = adaptive(light: rgb(20, 18, 30, 0.08), dark: rgb(255, 255, 255, 0.10))
    static let graphFill = adaptive(light: rgb(116, 98, 224, 0.14), dark: rgb(169, 155, 248, 0.18))
    static let cardBackground = adaptive(
        light: rgb(255, 255, 255, 0.58),
        dark: rgb(255, 255, 255, 0.06)
    )
    static let warningBackground = adaptive(
        light: rgb(168, 104, 16, 0.10),
        dark: rgb(247, 193, 104, 0.15)
    )
    static let warningBorder = adaptive(
        light: rgb(168, 104, 16, 0.32),
        dark: rgb(247, 193, 104, 0.36)
    )
    static let dangerBackground = adaptive(
        light: rgb(196, 54, 69, 0.09),
        dark: rgb(255, 128, 140, 0.15)
    )
    static let dangerBorder = adaptive(
        light: rgb(196, 54, 69, 0.30),
        dark: rgb(255, 128, 140, 0.36)
    )

    static func font(_ size: CGFloat, weight: NSFont.Weight = .regular) -> NSFont {
        NSFont.systemFont(ofSize: size, weight: weight)
    }

    static func monospacedFont(_ size: CGFloat, weight: NSFont.Weight = .medium) -> NSFont {
        NSFont.monospacedDigitSystemFont(ofSize: size, weight: weight)
    }
}
