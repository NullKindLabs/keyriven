import Foundation
import KeyrivenBridge

/// Native-discovered application. Only discovery, launch target and icon
/// reference are owned here; matching, ranking and frecency live in Rust.
struct NativeApp: Codable, Equatable {
    let id: String
    let name: String
    let subtitle: String
    let keywords: [String]
    let iconRef: String
    let launchTarget: String

    /// Built-in launcher command that opens the optional Monitor dashboard.
    static let monitorCommandID = "io.github.prakhar-1005.keyriven.monitor-command"
    /// Core result ids are namespaced as `app:<catalog id>` by the Rust bridge.
    static let monitorCommandResultID = "app:\(monitorCommandID)"
    static let monitorCommandIconRef = "symbol:waveform.path.ecg"

    static var monitorCommand: NativeApp {
        NativeApp(
            id: monitorCommandID,
            name: "Keyriven Monitor",
            subtitle: "Command · Remote host dashboard",
            keywords: ["monitor", "hosts", "remote", "ssh", "metrics", "dashboard", "system", "tailscale"],
            iconRef: monitorCommandIconRef,
            launchTarget: ""
        )
    }

    /// Meaningful first row shown before installed apps finish loading.
    static let applicationsCommandID = "io.github.prakhar-1005.keyriven.applications-command"
    static let applicationsCommandResultID = "app:\(applicationsCommandID)"

    static var applicationsCommand: NativeApp {
        NativeApp(
            id: applicationsCommandID,
            name: "Applications",
            subtitle: "Folder · Installed applications",
            keywords: ["applications", "apps", "programs", "folder", "folders"],
            iconRef: "/Applications",
            launchTarget: "/Applications"
        )
    }

    var coreApp: CoreApp {
        CoreApp(
            id: id,
            name: name,
            subtitle: subtitle,
            keywords: keywords,
            iconRef: iconRef,
            launchTarget: launchTarget
        )
    }
}

extension CoreResult {
    /// Identify the built-in Monitor command by its core result id (never by
    /// display title) so ordinary apps keep normal launch behavior.
    var isMonitorCommand: Bool {
        kind == CoreResultKind.app.rawValue && id == NativeApp.monitorCommandResultID
    }
}

private struct AppCacheFile: Codable {
    let version: Int
    let apps: [NativeApp]
}

/// Scans standard macOS application folders and persists a small JSON cache so
/// the palette can render immediately while a background refresh runs.
enum AppCatalog {
    static let cacheVersion = 1

    static func applicationSupportDirectory() -> URL {
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? FileManager.default.homeDirectoryForCurrentUser
                .appendingPathComponent("Library/Application Support", isDirectory: true)
        return base.appendingPathComponent("Keyriven", isDirectory: true)
    }

    static func cacheURL() -> URL {
        applicationSupportDirectory().appendingPathComponent("apps-cache.json")
    }

    static func usageURL() -> URL {
        applicationSupportDirectory().appendingPathComponent("usage.json")
    }

    static func applicationDirectories() -> [URL] {
        let home = FileManager.default.homeDirectoryForCurrentUser
        let candidates: [URL] = [
            home.appendingPathComponent("Applications", isDirectory: true),
            URL(fileURLWithPath: "/Applications", isDirectory: true),
            URL(fileURLWithPath: "/Applications/Utilities", isDirectory: true),
            URL(fileURLWithPath: "/System/Applications", isDirectory: true),
            URL(fileURLWithPath: "/System/Applications/Utilities", isDirectory: true),
        ]
        var seen = Set<String>()
        return candidates.filter { seen.insert($0.standardizedFileURL.path).inserted }
    }

    static func loadCache(from url: URL) -> [NativeApp]? {
        guard let data = try? Data(contentsOf: url),
              let cache = try? JSONDecoder().decode(AppCacheFile.self, from: data),
              cache.version == cacheVersion
        else {
            return nil
        }
        return cache.apps
    }

    @discardableResult
    static func saveCache(_ apps: [NativeApp], to url: URL) -> Bool {
        let cache = AppCacheFile(version: cacheVersion, apps: apps)
        guard let data = try? JSONEncoder().encode(cache) else { return false }
        do {
            try FileManager.default.createDirectory(
                at: url.deletingLastPathComponent(),
                withIntermediateDirectories: true
            )
            try data.write(to: url, options: .atomic)
            return true
        } catch {
            return false
        }
    }

    /// Discover `.app` bundles under the given roots. User Applications win
    /// over system copies with the same bundle identifier; package interiors
    /// are never traversed and hidden entries are skipped.
    static func scan(directories: [URL] = applicationDirectories()) -> [NativeApp] {
        let fileManager = FileManager.default
        let keys: [URLResourceKey] = [.isDirectoryKey, .isPackageKey]
        let options: FileManager.DirectoryEnumerationOptions = [.skipsHiddenFiles, .skipsPackageDescendants]
        var byIdentifier: [String: NativeApp] = [:]

        for root in directories {
            let rootURL = root.standardizedFileURL
            let rootDepth = rootURL.pathComponents.count
            guard let enumerator = fileManager.enumerator(
                at: rootURL,
                includingPropertiesForKeys: keys,
                options: options,
                errorHandler: { _, _ in true }
            ) else {
                continue
            }
            for case let url as URL in enumerator {
                let standardized = url.standardizedFileURL
                let depth = standardized.pathComponents.count - rootDepth
                if depth > 4 {
                    enumerator.skipDescendants()
                    continue
                }
                guard standardized.pathExtension.lowercased() == "app" else { continue }
                enumerator.skipDescendants()
                guard let app = readApp(at: standardized, root: rootURL) else { continue }
                if byIdentifier[app.id] == nil {
                    byIdentifier[app.id] = app
                }
            }
        }

        return byIdentifier.values.sorted { lhs, rhs in
            let left = lhs.name.lowercased()
            let right = rhs.name.lowercased()
            if left != right { return left < right }
            return lhs.id < rhs.id
        }
    }

    private static func readApp(at url: URL, root: URL) -> NativeApp? {
        let infoURL = url.appendingPathComponent("Contents/Info.plist")
        guard let data = try? Data(contentsOf: infoURL),
              let plist = try? PropertyListSerialization.propertyList(from: data, options: [], format: nil),
              let dictionary = plist as? [String: Any]
        else {
            return nil
        }

        func text(_ key: String) -> String {
            (dictionary[key] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        }

        let bundleName = url.deletingPathExtension().lastPathComponent
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let displayName = [text("CFBundleDisplayName"), text("CFBundleName")]
            .first { !$0.isEmpty } ?? bundleName
        guard !displayName.isEmpty else { return nil }

        let path = url.path
        let bundleIdentifier = text("CFBundleIdentifier")
        let identifier = bundleIdentifier.isEmpty ? path : bundleIdentifier
        let executable = text("CFBundleExecutable")
        let category = text("LSApplicationCategoryType")
        let utilities = root.path.contains("/Utilities")

        var keywords: [String] = []
        if !category.isEmpty {
            keywords.append(category)
            if let leaf = category.split(separator: ".").last {
                keywords.append(String(leaf))
            }
        }
        if !executable.isEmpty { keywords.append(executable) }
        if displayName != bundleName, !bundleName.isEmpty { keywords.append(bundleName) }
        let locationKeywords: [String] = utilities ? ["utilities", "utility"] : ["applications", "application"]
        keywords.append(contentsOf: locationKeywords)

        return NativeApp(
            id: identifier,
            name: displayName,
            subtitle: utilities ? "Application · Utilities" : "Application",
            keywords: keywords,
            iconRef: path,
            launchTarget: path
        )
    }
}
