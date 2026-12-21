import AppKit

/// Native launch, clipboard and error presentation. Never invokes a shell.
enum SystemIntegration {
    @discardableResult
    static func open(path: String) -> Bool {
        guard !path.isEmpty, FileManager.default.fileExists(atPath: path) else {
            return false
        }
        return NSWorkspace.shared.open(URL(fileURLWithPath: path))
    }

    static func copyToClipboard(_ text: String) {
        let pasteboard = NSPasteboard.general
        pasteboard.clearContents()
        pasteboard.setString(text, forType: .string)
    }
}
