import AppKit
import KeyrivenBridge

/// Real macOS icons for apps and files, plus SF Symbols for calculator and
/// hint rows. Images are cached by icon reference for fast scrolling updates.
final class IconProvider {
    static let shared = IconProvider()

    private var cache: [String: NSImage] = [:]
    private let iconSize = NSSize(width: 32, height: 32)

    private lazy var calculatorImage: NSImage? = {
        let configuration = NSImage.SymbolConfiguration(pointSize: 18, weight: .semibold)
        return NSImage(systemSymbolName: "plus.forwardslash.minus", accessibilityDescription: "Calculator")?
            .withSymbolConfiguration(configuration)
    }()

    private lazy var hintImage: NSImage? = {
        let configuration = NSImage.SymbolConfiguration(pointSize: 18, weight: .medium)
        return NSImage(systemSymbolName: "info.circle", accessibilityDescription: "Information")?
            .withSymbolConfiguration(configuration)
    }()

    private lazy var monitorImage: NSImage? = {
        let configuration = NSImage.SymbolConfiguration(pointSize: 18, weight: .medium)
        return NSImage(systemSymbolName: "waveform.path.ecg", accessibilityDescription: "Monitor")?
            .withSymbolConfiguration(configuration)
    }()

    private lazy var snippetImage: NSImage? = {
        let configuration = NSImage.SymbolConfiguration(pointSize: 17, weight: .medium)
        return NSImage(systemSymbolName: "text.badge.plus", accessibilityDescription: "Snippet")?
            .withSymbolConfiguration(configuration)
    }()

    private lazy var quicklinkImage: NSImage? = {
        let configuration = NSImage.SymbolConfiguration(pointSize: 17, weight: .medium)
        return NSImage(systemSymbolName: "link", accessibilityDescription: "Quicklink")?
            .withSymbolConfiguration(configuration)
    }()

    private lazy var commandImage: NSImage? = {
        let configuration = NSImage.SymbolConfiguration(pointSize: 17, weight: .medium)
        return NSImage(systemSymbolName: "terminal", accessibilityDescription: "Command")?
            .withSymbolConfiguration(configuration)
    }()

    private lazy var windowImage: NSImage? = {
        let configuration = NSImage.SymbolConfiguration(pointSize: 17, weight: .medium)
        return NSImage(systemSymbolName: "macwindow", accessibilityDescription: "Window")?
            .withSymbolConfiguration(configuration)
    }()

    private lazy var clipboardImage: NSImage? = {
        let configuration = NSImage.SymbolConfiguration(pointSize: 17, weight: .medium)
        return NSImage(systemSymbolName: "doc.on.clipboard", accessibilityDescription: "Clipboard")?
            .withSymbolConfiguration(configuration)
    }()

    private lazy var aiImage: NSImage? = {
        let configuration = NSImage.SymbolConfiguration(pointSize: 18, weight: .semibold)
        return NSImage(systemSymbolName: "questionmark.circle", accessibilityDescription: "AI")?
            .withSymbolConfiguration(configuration)
    }()

    func icon(for result: CoreResult) -> NSImage? {
        switch result.resultKind {
        case .calculator:
            return calculatorImage
        case .ai:
            return aiImage
        case .hint:
            return hintImage
        case .snippet:
            return snippetImage
        case .quicklink:
            return quicklinkImage
        case .clipboard:
            return clipboardImage
        case .command:
            return commandImage
        case .window:
            return windowImage
        case .app, .file:
            return fileSystemIcon(for: result)
        }
    }

    private func fileSystemIcon(for result: CoreResult) -> NSImage? {
        if result.iconRef == NativeApp.monitorCommandIconRef {
            return monitorImage
        }
        let path = result.iconRef.isEmpty ? result.value : result.iconRef
        guard !path.isEmpty else { return nil }
        let key = "\(result.kind):\(path)"
        if let cached = cache[key] {
            return cached
        }
        let image = NSWorkspace.shared.icon(forFile: path)
        image.size = iconSize
        if cache.count > 256 {
            cache.removeAll()
        }
        cache[key] = image
        return image
    }
}
