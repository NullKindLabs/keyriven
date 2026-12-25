import CKeyrivenCore
import Foundation

/// Errors surfaced by the shared Rust core bridge.
public enum KeyrivenCoreError: Error, LocalizedError, Equatable {
    case unavailable
    case encodingFailed
    case callFailed(String)

    public var errorDescription: String? {
        switch self {
        case .unavailable:
            return "The shared Keyriven core could not be started."
        case .encodingFailed:
            return "The request could not be encoded."
        case .callFailed(let call):
            return "The shared Keyriven core rejected the \(call) call."
        }
    }
}

/// Native-discovered application passed to the Rust ranker.
public struct CoreApp: Codable, Equatable {
    public var id: String
    public var name: String
    public var subtitle: String
    public var keywords: [String]
    public var iconRef: String
    public var launchTarget: String

    public init(
        id: String,
        name: String,
        subtitle: String = "",
        keywords: [String] = [],
        iconRef: String = "",
        launchTarget: String = ""
    ) {
        self.id = id
        self.name = name
        self.subtitle = subtitle
        self.keywords = keywords
        self.iconRef = iconRef
        self.launchTarget = launchTarget
    }
}

/// File candidate supplied by Spotlight (or a native file index).
public struct CoreFile: Codable, Equatable {
    public var path: String
    public var subtitle: String

    public init(path: String, subtitle: String = "") {
        self.path = path
        self.subtitle = subtitle
    }
}

public enum CoreResultKind: String {
    case app
    case file
    case calculator
    case ai
    case snippet
    case quicklink
    case clipboard
    case command
    case window
    case hint
}

public enum CoreAction: String {
    case launchApp = "launch_app"
    case openFile = "open_file"
    case askAi = "ask_ai"
    case openUrl = "open_url"
    case openCommand = "open_command"
    case focusWindow = "focus_window"
    case copy
    case none
}

/// One row produced by the Rust core. Titles, subtitles and ranking are never
/// computed in Swift; this is rendered as-is.
public struct CoreResult: Codable, Equatable, Identifiable {
    public var id: String
    public var kind: String
    public var title: String
    public var subtitle: String
    public var action: String
    public var value: String
    public var iconRef: String
    public var score: Int64
    public var actionable: Bool
    /// Present on clipboard rows so Pin/Unpin actions label accurately.
    public var pinned: Bool?

    public init(
        id: String,
        kind: String,
        title: String,
        subtitle: String,
        action: String,
        value: String,
        iconRef: String,
        score: Int64,
        actionable: Bool,
        pinned: Bool? = nil
    ) {
        self.id = id
        self.kind = kind
        self.title = title
        self.subtitle = subtitle
        self.action = action
        self.value = value
        self.iconRef = iconRef
        self.score = score
        self.actionable = actionable
        self.pinned = pinned
    }

    public var resultKind: CoreResultKind {
        CoreResultKind(rawValue: kind) ?? .hint
    }

    public var resultAction: CoreAction {
        CoreAction(rawValue: action) ?? .none
    }
}

/// Envelope returned by the core for one query.
public struct CoreSearchResponse: Codable, Equatable {
    public var mode: String
    public var query: String
    public var results: [CoreResult]
    public var fileQuery: String?
    public var filesReady: Bool
    public var error: String?

    public var isError: Bool {
        mode == "error" || error != nil
    }
}

/// Portable BYOK AI defaults returned by the shared Rust core.
public struct CoreAiDefaults: Codable, Equatable {
    public var baseUrl: String
    public var model: String
}

/// Prepared AI request from the shared Rust core. The API key is never part
/// of this payload; native clients attach it only to the configured endpoint.
public struct CoreAiPrepared: Codable, Equatable {
    public var question: String
    public var endpoint: String
    public var bodyJson: String
    /// True only for the official OpenCode Go Chat Completions endpoint.
    public var goEndpoint: Bool
}

/// Readable error produced by the portable AI helpers. Messages never contain
/// the API key, the question or the provider response body.
public struct KeyrivenAiFailure: Error, LocalizedError, Equatable {
    public let message: String

    public init(_ message: String) {
        self.message = message
    }

    public var errorDescription: String? {
        message
    }
}

private struct AiDefaultsEnvelope: Decodable {
    let ok: Bool
    let baseUrl: String?
    let model: String?
    let error: String?
}

private struct AiPreparedEnvelope: Decodable {
    let ok: Bool
    let question: String?
    let endpoint: String?
    let bodyJson: String?
    let goEndpoint: Bool?
    let error: String?
}

private struct AiAnswerEnvelope: Decodable {
    let ok: Bool
    let answer: String?
    let error: String?
}

private struct AiErrorMessageEnvelope: Decodable {
    let ok: Bool
    let message: String?
    let error: String?
}

private struct AiPreparePayload: Encodable {
    let query: String
    let baseUrl: String
    let model: String
}

/// Portable BYOK AI shaping exposed by the shared Rust core. No network I/O
/// and no API key ever enter the core; native code performs the async request.
public enum KeyrivenAi {
    public static func defaults() throws -> CoreAiDefaults {
        guard let raw = keyriven_core_ai_defaults() else {
            throw KeyrivenAiFailure("AI defaults are unavailable from the shared core")
        }
        defer { keyriven_core_string_free(raw) }
        guard let envelope = try? JSONDecoder().decode(
            AiDefaultsEnvelope.self,
            from: Data(String(cString: raw).utf8)
        ), envelope.ok, let baseUrl = envelope.baseUrl, let model = envelope.model else {
            throw KeyrivenAiFailure("AI defaults are unavailable from the shared core")
        }
        return CoreAiDefaults(baseUrl: baseUrl, model: model)
    }

    public static func prepare(query: String, baseUrl: String, model: String) throws -> CoreAiPrepared {
        let payload = AiPreparePayload(query: query, baseUrl: baseUrl, model: model)
        guard let data = try? JSONEncoder().encode(payload),
              let json = String(data: data, encoding: .utf8)
        else {
            throw KeyrivenAiFailure("AI request could not be encoded")
        }
        guard let raw = json.withCString({ keyriven_core_ai_prepare($0) }) else {
            throw KeyrivenAiFailure("AI request could not be prepared")
        }
        defer { keyriven_core_string_free(raw) }
        guard let envelope = try? JSONDecoder().decode(
            AiPreparedEnvelope.self,
            from: Data(String(cString: raw).utf8)
        ) else {
            throw KeyrivenAiFailure("AI request could not be prepared")
        }
        guard envelope.ok,
              let question = envelope.question,
              let endpoint = envelope.endpoint,
              let bodyJson = envelope.bodyJson
        else {
            throw KeyrivenAiFailure(envelope.error ?? "AI request could not be prepared")
        }
        return CoreAiPrepared(
            question: question,
            endpoint: endpoint,
            bodyJson: bodyJson,
            goEndpoint: envelope.goEndpoint ?? false
        )
    }

    public static func parseResponse(_ body: String) throws -> String {
        guard let raw = body.withCString({ keyriven_core_ai_parse_response($0) }) else {
            throw KeyrivenAiFailure("Unexpected AI response")
        }
        defer { keyriven_core_string_free(raw) }
        guard let envelope = try? JSONDecoder().decode(
            AiAnswerEnvelope.self,
            from: Data(String(cString: raw).utf8)
        ) else {
            throw KeyrivenAiFailure("Unexpected AI response")
        }
        guard envelope.ok, let answer = envelope.answer else {
            throw KeyrivenAiFailure(envelope.error ?? "Unexpected AI response")
        }
        return answer
    }

    /// Safe, bounded HTTP failure description from the shared core. Only short
    /// provider error type/code tokens may be appended; raw body, key, question
    /// and provider message text are never echoed.
    public static func httpErrorMessage(status: Int, body: String) -> String {
        let fallback = "AI provider returned HTTP \(status) — check base URL, model and key"
        guard status >= 0, status <= Int(UInt32.max) else { return fallback }
        guard let raw = body.withCString({
            keyriven_core_ai_http_error(UInt32(status), $0)
        }) else {
            return fallback
        }
        defer { keyriven_core_string_free(raw) }
        guard let envelope = try? JSONDecoder().decode(
            AiErrorMessageEnvelope.self,
            from: Data(String(cString: raw).utf8)
        ), envelope.ok, let message = envelope.message, !message.isEmpty else {
            return fallback
        }
        return message
    }
}

public struct CoreFavorite: Codable, Equatable {
    public var kind: String
    public var key: String

    public init(kind: String, key: String) {
        self.kind = kind
        self.key = key
    }
}

public struct CoreQuicklink: Codable, Equatable {
    public var label: String
    public var url: String
    public var alias: String

    public init(label: String, url: String, alias: String = "") {
        self.label = label
        self.url = url
        self.alias = alias
    }
}

public struct CoreSnippet: Codable, Equatable {
    public var name: String
    public var text: String

    public init(name: String, text: String) {
        self.name = name
        self.text = text
    }
}

public struct CorePersonalization: Codable, Equatable {
    public var favorites: [CoreFavorite]
    public var quicklinks: [CoreQuicklink]
    public var snippets: [CoreSnippet]
    public var clipboardEnabled: Bool
    public var clipboardPaused: Bool
    public var clipboardExclusions: [String]
    public var clipboardRetentionDays: Int

    public init(
        favorites: [CoreFavorite] = [],
        quicklinks: [CoreQuicklink] = [],
        snippets: [CoreSnippet] = [],
        clipboardEnabled: Bool = false,
        clipboardPaused: Bool = false,
        clipboardExclusions: [String] = [],
        clipboardRetentionDays: Int = 7
    ) {
        self.favorites = favorites
        self.quicklinks = quicklinks
        self.snippets = snippets
        self.clipboardEnabled = clipboardEnabled
        self.clipboardPaused = clipboardPaused
        self.clipboardExclusions = clipboardExclusions
        self.clipboardRetentionDays = clipboardRetentionDays
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        favorites = try container.decodeIfPresent([CoreFavorite].self, forKey: .favorites) ?? []
        quicklinks = try container.decodeIfPresent([CoreQuicklink].self, forKey: .quicklinks) ?? []
        snippets = try container.decodeIfPresent([CoreSnippet].self, forKey: .snippets) ?? []
        clipboardEnabled = try container.decodeIfPresent(Bool.self, forKey: .clipboardEnabled) ?? false
        clipboardPaused = try container.decodeIfPresent(Bool.self, forKey: .clipboardPaused) ?? false
        clipboardExclusions = try container.decodeIfPresent([String].self, forKey: .clipboardExclusions) ?? []
        clipboardRetentionDays = try container.decodeIfPresent(Int.self, forKey: .clipboardRetentionDays) ?? 7
    }
}

public struct CoreContextAction: Codable, Equatable {
    public var id: String
    public var label: String
    public var kind: String

    public init(id: String, label: String, kind: String) {
        self.id = id
        self.label = label
        self.kind = kind
    }
}

public struct CoreClipboardEntry: Codable, Equatable, Identifiable {
    public var id: String
    public var text: String
    public var pinned: Bool
    public var createdAt: UInt64
    public var source: String

    public init(id: String, text: String, pinned: Bool, createdAt: UInt64, source: String) {
        self.id = id
        self.text = text
        self.pinned = pinned
        self.createdAt = createdAt
        self.source = source
    }
}

public struct CoreClipboardList: Equatable {
    public var enabled: Bool
    public var paused: Bool
    public var entries: [CoreClipboardEntry]
    public var totalBytes: Int
    public var maxEntries: Int
    public var maxItemBytes: Int
    public var maxTotalBytes: Int
    public var retentionDays: Int

    public init(
        enabled: Bool,
        paused: Bool,
        entries: [CoreClipboardEntry],
        totalBytes: Int,
        maxEntries: Int,
        maxItemBytes: Int,
        maxTotalBytes: Int,
        retentionDays: Int
    ) {
        self.enabled = enabled
        self.paused = paused
        self.entries = entries
        self.totalBytes = totalBytes
        self.maxEntries = maxEntries
        self.maxItemBytes = maxItemBytes
        self.maxTotalBytes = maxTotalBytes
        self.retentionDays = retentionDays
    }
}

public struct CoreClipboardRecordOutcome: Equatable {
    public var recorded: Bool
    public var reason: String?
    public var id: String?

    public var message: String {
        if recorded { return "Captured clipboard text" }
        switch reason {
        case "disabled": return "Clipboard history is off"
        case "paused": return "Clipboard capture is paused"
        case "platform-sensitive": return "Clipboard content is marked sensitive; not captured"
        case "excluded": return "Clipboard text matched an exclusion"
        case "too_large": return "Clipboard text is too large to save"
        case "empty", "not_text": return "Clipboard has no plain text"
        case "bounds": return "Clipboard history is full of pinned items"
        default: return "Clipboard text was not captured"
        }
    }
}

private struct PersonalizationEnvelope: Decodable {
    let ok: Bool
    let personalization: CorePersonalization?
    let error: String?
}

private struct FavoriteToggleEnvelope: Decodable {
    let ok: Bool
    let favorite: Bool?
    let personalization: CorePersonalization?
    let error: String?
}

private struct ContextActionsEnvelope: Decodable {
    let ok: Bool
    let actions: [CoreContextAction]?
    let error: String?
}

private struct ClipboardRecordEnvelope: Decodable {
    let ok: Bool
    let recorded: Bool?
    let reason: String?
    let id: String?
    let error: String?
}

private struct ClipboardListEnvelope: Decodable {
    let ok: Bool
    let enabled: Bool?
    let paused: Bool?
    let entries: [CoreClipboardEntry]?
    let totalBytes: Int?
    let maxEntries: Int?
    let maxItemBytes: Int?
    let maxTotalBytes: Int?
    let retentionDays: Int?
    let error: String?
}

private struct ClipboardDeleteEnvelope: Decodable {
    let ok: Bool
    let deleted: Bool?
    let error: String?
}

private struct ClipboardCountEnvelope: Decodable {
    let ok: Bool
    let cleared: Int?
    let error: String?
}

private struct SimpleOkEnvelope: Decodable {
    let ok: Bool
    let error: String?
}

private struct PersonalizationPayload: Encodable {
    let data: CorePersonalization

    func encode(to encoder: Encoder) throws {
        try data.encode(to: encoder)
    }
}

private struct ContextActionRequestPayload: Encodable {
    let kind: String
    let action: String
    let favorite: Bool
    let pinned: Bool
}

private struct ClipboardQueryPayload: Encodable {
    let query: String
}

private struct SearchRequestPayload: Encodable {
    let query: String
    let files: [CoreFile]
    let filesReady: Bool
    let useIndexedFiles: Bool
    let maxResults: Int
    let now: UInt64
    let date: String
}

private struct CatalogPayload: Encodable {
    let apps: [CoreApp]
}

private struct FileIndexPayload: Encodable {
    let files: [CoreFile]
}

/// Thin Swift wrapper over the C ABI exported by the shared Rust crate.
/// All routing, calculation, ranking and frecency state stays in Rust.
public final class KeyrivenCore {
    private let handle: OpaquePointer

    public static var version: String {
        guard let pointer = keyriven_core_version() else { return "" }
        return String(cString: pointer)
    }

    public init(usagePath: String? = nil) throws {
        let created: OpaquePointer?
        if let usagePath = usagePath {
            created = usagePath.withCString { keyriven_core_new($0) }
        } else {
            created = keyriven_core_new(nil)
        }
        guard let created = created else {
            throw KeyrivenCoreError.unavailable
        }
        handle = created
    }

    deinit {
        keyriven_core_free(handle)
    }

    func withRawHandle<T>(_ body: (OpaquePointer) -> T) -> T {
        body(handle)
    }

    public func setCatalog(_ apps: [CoreApp]) throws {
        let json = try Self.encode(CatalogPayload(apps: apps))
        let status = json.withCString { keyriven_core_set_catalog(handle, $0) }
        guard status == 0 else {
            throw KeyrivenCoreError.callFailed("set_catalog")
        }
    }

    public func setFiles(_ files: [CoreFile]) throws {
        let json = try Self.encode(FileIndexPayload(files: files))
        let status = json.withCString { keyriven_core_set_files(handle, $0) }
        guard status == 0 else {
            throw KeyrivenCoreError.callFailed("set_files")
        }
    }

    public func search(
        query: String,
        files: [CoreFile] = [],
        filesReady: Bool = true,
        useIndexedFiles: Bool = false,
        maxResults: Int = 6,
        now: UInt64 = UInt64(Date().timeIntervalSince1970),
        date: String = ""
    ) throws -> CoreSearchResponse {
        let payload = SearchRequestPayload(
            query: query,
            files: files,
            filesReady: filesReady,
            useIndexedFiles: useIndexedFiles,
            maxResults: maxResults,
            now: now,
            date: date
        )
        let json = try Self.encode(payload)
        guard let raw = json.withCString({ keyriven_core_search(handle, $0) }) else {
            throw KeyrivenCoreError.callFailed("search")
        }
        defer { keyriven_core_string_free(raw) }
        let text = String(cString: raw)
        guard let data = text.data(using: .utf8) else {
            throw KeyrivenCoreError.callFailed("search")
        }
        do {
            return try JSONDecoder().decode(CoreSearchResponse.self, from: data)
        } catch {
            throw KeyrivenCoreError.callFailed("search")
        }
    }

    @discardableResult
    public func recordUse(
        kind: String,
        value: String,
        now: UInt64 = UInt64(Date().timeIntervalSince1970)
    ) -> Bool {
        guard kind == CoreResultKind.app.rawValue
            || kind == CoreResultKind.file.rawValue
            || kind == CoreResultKind.command.rawValue
        else {
            return false
        }
        return kind.withCString { kindPointer in
            value.withCString { valuePointer in
                keyriven_core_record_use(handle, kindPointer, valuePointer, now) == 0
            }
        }
    }

    /// Record a successful launch/open for a core-produced app or file result.
    @discardableResult
    public func recordUse(
        for result: CoreResult,
        now: UInt64 = UInt64(Date().timeIntervalSince1970)
    ) -> Bool {
        if result.resultKind == .command {
            return recordUse(kind: "command", value: result.id, now: now)
        }
        return recordUse(kind: result.kind, value: result.value, now: now)
    }

    /// Current local date formatted as YYYY-MM-DD for `{date}` snippets.
    public static func localDateString(_ date: Date = Date()) -> String {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.calendar = Calendar(identifier: .gregorian)
        formatter.timeZone = TimeZone.current
        formatter.dateFormat = "yyyy-MM-dd"
        return formatter.string(from: date)
    }

    public func personalization() throws -> CorePersonalization {
        guard let raw = keyriven_core_personalization_get(handle) else {
            throw KeyrivenCoreError.callFailed("personalization_get")
        }
        defer { keyriven_core_string_free(raw) }
        let text = String(cString: raw)
        guard let data = text.data(using: .utf8),
              let envelope = try? JSONDecoder().decode(PersonalizationEnvelope.self, from: data),
              envelope.ok,
              let value = envelope.personalization
        else {
            throw KeyrivenCoreError.callFailed("personalization_get")
        }
        return value
    }

    @discardableResult
    public func setPersonalization(_ value: CorePersonalization) throws -> CorePersonalization {
        let json = try Self.encode(PersonalizationPayload(data: value))
        guard let raw = json.withCString({ keyriven_core_personalization_set(handle, $0) }) else {
            throw KeyrivenCoreError.callFailed("personalization_set")
        }
        defer { keyriven_core_string_free(raw) }
        let text = String(cString: raw)
        guard let data = text.data(using: .utf8),
              let envelope = try? JSONDecoder().decode(PersonalizationEnvelope.self, from: data)
        else {
            throw KeyrivenCoreError.callFailed("personalization_set")
        }
        guard envelope.ok, let saved = envelope.personalization else {
            throw KeyrivenAiFailure(envelope.error ?? "Settings could not be saved")
        }
        return saved
    }

    public func toggleFavorite(
        kind: String,
        key: String
    ) throws -> (favorite: Bool, personalization: CorePersonalization) {
        guard let raw = kind.withCString({ kindPtr in
            key.withCString({ keyPtr in
                keyriven_core_favorite_toggle(handle, kindPtr, keyPtr)
            })
        }) else {
            throw KeyrivenCoreError.callFailed("favorite_toggle")
        }
        defer { keyriven_core_string_free(raw) }
        let text = String(cString: raw)
        guard let data = text.data(using: .utf8),
              let envelope = try? JSONDecoder().decode(FavoriteToggleEnvelope.self, from: data)
        else {
            throw KeyrivenCoreError.callFailed("favorite_toggle")
        }
        guard envelope.ok,
              let favorite = envelope.favorite,
              let personalization = envelope.personalization
        else {
            throw KeyrivenAiFailure(envelope.error ?? "Favorite could not be updated")
        }
        return (favorite, personalization)
    }

    public func contextActions(for result: CoreResult, favorite: Bool) -> [CoreContextAction] {
        let payload = ContextActionRequestPayload(
            kind: result.kind,
            action: result.action,
            favorite: favorite,
            pinned: result.pinned ?? false
        )
        guard let data = try? JSONEncoder().encode(payload),
              let json = String(data: data, encoding: .utf8),
              let raw = json.withCString({ keyriven_core_context_actions($0) })
        else {
            return []
        }
        defer { keyriven_core_string_free(raw) }
        let text = String(cString: raw)
        guard let responseData = text.data(using: .utf8),
              let envelope = try? JSONDecoder().decode(ContextActionsEnvelope.self, from: responseData),
              envelope.ok,
              let actions = envelope.actions
        else {
            return []
        }
        return actions
    }

    @discardableResult
    public func clipboardRecord(
        text: String,
        source: String = "macos",
        sensitive: Bool = false,
        now: UInt64 = UInt64(Date().timeIntervalSince1970)
    ) -> CoreClipboardRecordOutcome {
        guard let raw = text.withCString({ textPtr in
            source.withCString({ sourcePtr in
                keyriven_core_clipboard_record(
                    handle,
                    textPtr,
                    sourcePtr,
                    sensitive ? 1 : 0,
                    now
                )
            })
        }) else {
            return CoreClipboardRecordOutcome(recorded: false, reason: "unavailable", id: nil)
        }
        defer { keyriven_core_string_free(raw) }
        let json = String(cString: raw)
        guard let data = json.data(using: .utf8),
              let envelope = try? JSONDecoder().decode(ClipboardRecordEnvelope.self, from: data),
              envelope.ok
        else {
            return CoreClipboardRecordOutcome(recorded: false, reason: "unavailable", id: nil)
        }
        return CoreClipboardRecordOutcome(
            recorded: envelope.recorded ?? false,
            reason: envelope.reason,
            id: envelope.id
        )
    }

    public func clipboardList(query: String = "") throws -> CoreClipboardList {
        let json = try Self.encode(ClipboardQueryPayload(query: query))
        guard let raw = json.withCString({ keyriven_core_clipboard_list(handle, $0) }) else {
            throw KeyrivenCoreError.callFailed("clipboard_list")
        }
        defer { keyriven_core_string_free(raw) }
        let text = String(cString: raw)
        guard let data = text.data(using: .utf8),
              let envelope = try? JSONDecoder().decode(ClipboardListEnvelope.self, from: data),
              envelope.ok
        else {
            throw KeyrivenAiFailure("Clipboard history is unavailable")
        }
        return CoreClipboardList(
            enabled: envelope.enabled ?? false,
            paused: envelope.paused ?? false,
            entries: envelope.entries ?? [],
            totalBytes: envelope.totalBytes ?? 0,
            maxEntries: envelope.maxEntries ?? 100,
            maxItemBytes: envelope.maxItemBytes ?? 65_536,
            maxTotalBytes: envelope.maxTotalBytes ?? 1_048_576,
            retentionDays: envelope.retentionDays ?? 7
        )
    }

    public func clipboardPin(id: String, pinned: Bool) throws {
        guard let raw = id.withCString({
            keyriven_core_clipboard_pin(handle, $0, pinned ? 1 : 0)
        }) else {
            throw KeyrivenCoreError.callFailed("clipboard_pin")
        }
        defer { keyriven_core_string_free(raw) }
        let text = String(cString: raw)
        guard let data = text.data(using: .utf8),
              let envelope = try? JSONDecoder().decode(SimpleOkEnvelope.self, from: data),
              envelope.ok
        else {
            throw KeyrivenAiFailure("Clipboard entry could not be updated")
        }
    }

    public func clipboardDelete(id: String) throws -> Bool {
        guard let raw = id.withCString({ keyriven_core_clipboard_delete(handle, $0) }) else {
            throw KeyrivenCoreError.callFailed("clipboard_delete")
        }
        defer { keyriven_core_string_free(raw) }
        let text = String(cString: raw)
        guard let data = text.data(using: .utf8),
              let envelope = try? JSONDecoder().decode(ClipboardDeleteEnvelope.self, from: data),
              envelope.ok
        else {
            throw KeyrivenAiFailure("Clipboard entry could not be deleted")
        }
        return envelope.deleted ?? false
    }

    @discardableResult
    public func clipboardClear() throws -> Int {
        guard let raw = keyriven_core_clipboard_clear(handle) else {
            throw KeyrivenCoreError.callFailed("clipboard_clear")
        }
        defer { keyriven_core_string_free(raw) }
        let text = String(cString: raw)
        guard let data = text.data(using: .utf8),
              let envelope = try? JSONDecoder().decode(ClipboardCountEnvelope.self, from: data),
              envelope.ok
        else {
            throw KeyrivenAiFailure("Clipboard history could not be cleared")
        }
        return envelope.cleared ?? 0
    }

    private static func encode<T: Encodable>(_ value: T) throws -> String {
        do {
            let data = try JSONEncoder().encode(value)
            guard let text = String(data: data, encoding: .utf8) else {
                throw KeyrivenCoreError.encodingFailed
            }
            return text
        } catch let error as KeyrivenCoreError {
            throw error
        } catch {
            throw KeyrivenCoreError.encodingFailed
        }
    }
}
