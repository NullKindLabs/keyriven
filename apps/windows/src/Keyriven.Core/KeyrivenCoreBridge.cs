using System.Runtime.InteropServices;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace Keyriven.Core;

/// <summary>
/// Managed wrapper around the single shared Rust launcher core. All routing,
/// calculator evaluation, fuzzy ranking, frecency persistence and hint text are
/// produced in Rust; this class only marshals JSON across the C ABI.
/// </summary>
public sealed partial class KeyrivenCoreBridge : IDisposable
{
    private static readonly JsonSerializerOptions JsonOptions = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        PropertyNameCaseInsensitive = true,
        DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull,
    };

    private readonly object _gate = new();
    private IntPtr _handle;

    public static string Version
    {
        get
        {
            var pointer = CoreInterop.keyriven_core_version();
            return pointer == IntPtr.Zero ? string.Empty : Marshal.PtrToStringUTF8(pointer) ?? string.Empty;
        }
    }

    public KeyrivenCoreBridge(string? usagePath = null)
    {
        _handle = CoreInterop.keyriven_core_new(usagePath);
        if (_handle == IntPtr.Zero)
        {
            throw new InvalidOperationException("The shared Keyriven core could not be started.");
        }
    }

    ~KeyrivenCoreBridge()
    {
        ReleaseHandle();
    }

    public void SetCatalog(IEnumerable<CoreApp> apps)
    {
        var payload = new CatalogPayload { Apps = apps.ToList() };
        var json = JsonSerializer.Serialize(payload, JsonOptions);
        lock (_gate)
        {
            var handle = RequireHandle();
            var status = CoreInterop.keyriven_core_set_catalog(handle, json);
            if (status != 0)
            {
                throw new InvalidOperationException($"set_catalog failed with status {status}.");
            }
        }
    }

    public void SetFiles(IEnumerable<CoreFile> files)
    {
        var payload = new FileIndexPayload { Files = files.ToList() };
        var json = JsonSerializer.Serialize(payload, JsonOptions);
        lock (_gate)
        {
            var handle = RequireHandle();
            var status = CoreInterop.keyriven_core_set_files(handle, json);
            if (status != 0)
            {
                throw new InvalidOperationException($"set_files failed with status {status}.");
            }
        }
    }

    public CoreSearchResponse Search(
        string query,
        IReadOnlyList<CoreFile>? files = null,
        bool filesReady = true,
        bool useIndexedFiles = false,
        int maxResults = 6,
        ulong? now = null,
        string date = "")
    {
        var payload = new SearchPayload
        {
            Query = query,
            Files = files?.ToList() ?? new List<CoreFile>(),
            FilesReady = filesReady,
            UseIndexedFiles = useIndexedFiles,
            MaxResults = maxResults,
            Now = now ?? (ulong)DateTimeOffset.UtcNow.ToUnixTimeSeconds(),
            Date = date,
        };
        var json = JsonSerializer.Serialize(payload, JsonOptions);
        string responseText;
        lock (_gate)
        {
            var handle = RequireHandle();
            var raw = CoreInterop.keyriven_core_search(handle, json);
            if (raw == IntPtr.Zero)
            {
                throw new InvalidOperationException("search returned no response.");
            }
            try
            {
                responseText = Marshal.PtrToStringUTF8(raw)
                    ?? throw new InvalidOperationException("search returned invalid UTF-8.");
            }
            finally
            {
                CoreInterop.keyriven_core_string_free(raw);
            }
        }

        try
        {
            return JsonSerializer.Deserialize<CoreSearchResponse>(responseText, JsonOptions)
                ?? throw new InvalidOperationException("search returned an empty response.");
        }
        catch (JsonException ex)
        {
            throw new InvalidOperationException("search returned malformed JSON.", ex);
        }
    }

    public static string LocalDateString(DateTime? date = null) =>
        (date ?? DateTime.Now).ToString("yyyy-MM-dd", System.Globalization.CultureInfo.InvariantCulture);

    public CorePersonalization GetPersonalization()
    {
        string text;
        lock (_gate)
        {
            var handle = RequireHandle();
            text = TakeOwned(CoreInterop.keyriven_core_personalization_get(handle), "Personalization is unavailable.");
        }
        var envelope = JsonSerializer.Deserialize<PersonalizationEnvelope>(text, JsonOptions)
            ?? throw new InvalidOperationException("Personalization is unavailable.");
        if (!envelope.Ok || envelope.Personalization is null)
        {
            throw new InvalidOperationException(envelope.Error ?? "Personalization is unavailable.");
        }
        return envelope.Personalization;
    }

    public CorePersonalization SetPersonalization(CorePersonalization personalization)
    {
        ArgumentNullException.ThrowIfNull(personalization);
        var json = JsonSerializer.Serialize(personalization, JsonOptions);
        string text;
        lock (_gate)
        {
            var handle = RequireHandle();
            text = TakeOwned(CoreInterop.keyriven_core_personalization_set(handle, json), "Personalization could not be saved.");
        }
        var envelope = JsonSerializer.Deserialize<PersonalizationEnvelope>(text, JsonOptions)
            ?? throw new InvalidOperationException("Personalization could not be saved.");
        if (!envelope.Ok || envelope.Personalization is null)
        {
            throw new InvalidOperationException(envelope.Error ?? "Personalization could not be saved.");
        }
        return envelope.Personalization;
    }

    public CoreFavoriteToggleResult ToggleFavorite(string kind, string key)
    {
        string text;
        lock (_gate)
        {
            var handle = RequireHandle();
            text = TakeOwned(CoreInterop.keyriven_core_favorite_toggle(handle, kind, key), "Favorite could not be updated.");
        }
        var envelope = JsonSerializer.Deserialize<FavoriteToggleEnvelope>(text, JsonOptions)
            ?? throw new InvalidOperationException("Favorite could not be updated.");
        if (!envelope.Ok || envelope.Personalization is null)
        {
            throw new InvalidOperationException(envelope.Error ?? "Favorite could not be updated.");
        }
        return new CoreFavoriteToggleResult
        {
            Favorite = envelope.Favorite,
            Personalization = envelope.Personalization,
        };
    }

    public static List<CoreContextAction> ContextActions(CoreResult result, bool favorite)
    {
        ArgumentNullException.ThrowIfNull(result);
        var payload = JsonSerializer.Serialize(new
        {
            kind = result.Kind,
            action = result.Action,
            favorite,
            pinned = result.Pinned == true,
        }, JsonOptions);
        var text = TakeOwned(CoreInterop.keyriven_core_context_actions(payload), "Context actions are unavailable.");
        var envelope = JsonSerializer.Deserialize<ContextActionsEnvelope>(text, JsonOptions);
        return envelope?.Ok == true && envelope.Actions is not null
            ? envelope.Actions
            : new List<CoreContextAction>();
    }

    public CoreClipboardRecordOutcome ClipboardRecord(
        string text,
        string source = "windows",
        bool sensitive = false,
        ulong? now = null)
    {
        var timestamp = now ?? (ulong)DateTimeOffset.UtcNow.ToUnixTimeSeconds();
        string response;
        lock (_gate)
        {
            var handle = RequireHandle();
            response = TakeOwned(
                CoreInterop.keyriven_core_clipboard_record(handle, text, source, sensitive ? 1 : 0, timestamp),
                "Clipboard capture failed.");
        }
        var envelope = JsonSerializer.Deserialize<ClipboardRecordEnvelope>(response, JsonOptions);
        if (envelope?.Ok != true)
        {
            return new CoreClipboardRecordOutcome { Recorded = false, Reason = "unavailable" };
        }
        return new CoreClipboardRecordOutcome
        {
            Recorded = envelope.Recorded,
            Reason = envelope.Reason,
            Id = envelope.Id,
        };
    }

    public CoreClipboardList ClipboardList(string query = "")
    {
        var request = JsonSerializer.Serialize(new { query }, JsonOptions);
        string response;
        lock (_gate)
        {
            var handle = RequireHandle();
            response = TakeOwned(CoreInterop.keyriven_core_clipboard_list(handle, request), "Clipboard history is unavailable.");
        }
        var envelope = JsonSerializer.Deserialize<ClipboardListEnvelope>(response, JsonOptions)
            ?? throw new InvalidOperationException("Clipboard history is unavailable.");
        if (!envelope.Ok)
        {
            throw new InvalidOperationException(envelope.Error ?? "Clipboard history is unavailable.");
        }
        return new CoreClipboardList
        {
            Enabled = envelope.Enabled,
            Paused = envelope.Paused,
            Entries = envelope.Entries ?? new List<CoreClipboardEntry>(),
            TotalBytes = envelope.TotalBytes,
            MaxEntries = envelope.MaxEntries,
            MaxItemBytes = envelope.MaxItemBytes,
            MaxTotalBytes = envelope.MaxTotalBytes,
            RetentionDays = envelope.RetentionDays,
        };
    }

    public void ClipboardPin(string id, bool pinned)
    {
        string response;
        lock (_gate)
        {
            var handle = RequireHandle();
            response = TakeOwned(CoreInterop.keyriven_core_clipboard_pin(handle, id, pinned ? 1 : 0), "Clipboard entry could not be updated.");
        }
        EnsureOk(response, "Clipboard entry could not be updated.");
    }

    public bool ClipboardDelete(string id)
    {
        string response;
        lock (_gate)
        {
            var handle = RequireHandle();
            response = TakeOwned(CoreInterop.keyriven_core_clipboard_delete(handle, id), "Clipboard entry could not be deleted.");
        }
        var envelope = JsonSerializer.Deserialize<ClipboardDeleteEnvelope>(response, JsonOptions);
        if (envelope?.Ok != true)
        {
            throw new InvalidOperationException(envelope?.Error ?? "Clipboard entry could not be deleted.");
        }
        return envelope.Deleted;
    }

    public int ClipboardClear()
    {
        string response;
        lock (_gate)
        {
            var handle = RequireHandle();
            response = TakeOwned(CoreInterop.keyriven_core_clipboard_clear(handle), "Clipboard history could not be cleared.");
        }
        var envelope = JsonSerializer.Deserialize<ClipboardCountEnvelope>(response, JsonOptions);
        if (envelope?.Ok != true)
        {
            throw new InvalidOperationException(envelope?.Error ?? "Clipboard history could not be cleared.");
        }
        return envelope.Cleared;
    }

    private static string TakeOwned(IntPtr raw, string fallbackError)
    {
        if (raw == IntPtr.Zero)
        {
            throw new InvalidOperationException(fallbackError);
        }
        try
        {
            return Marshal.PtrToStringUTF8(raw) ?? throw new InvalidOperationException(fallbackError);
        }
        finally
        {
            CoreInterop.keyriven_core_string_free(raw);
        }
    }

    private static void EnsureOk(string response, string fallbackError)
    {
        var envelope = JsonSerializer.Deserialize<SimpleOkEnvelope>(response, JsonOptions);
        if (envelope?.Ok != true)
        {
            throw new InvalidOperationException(envelope?.Error ?? fallbackError);
        }
    }

    public bool RecordUse(string kind, string value, ulong? now = null)
    {
        if (kind is not ("app" or "file" or "command") || string.IsNullOrEmpty(value))
        {
            return false;
        }
        var timestamp = now ?? (ulong)DateTimeOffset.UtcNow.ToUnixTimeSeconds();
        lock (_gate)
        {
            if (_handle == IntPtr.Zero)
            {
                return false;
            }
            return CoreInterop.keyriven_core_record_use(_handle, kind, value, timestamp) == 0;
        }
    }

    public bool RecordUse(CoreResult result, ulong? now = null)
    {
        ArgumentNullException.ThrowIfNull(result);
        return result.Kind == "command"
            ? RecordUse("command", result.Id, now)
            : RecordUse(result.Kind, result.Value, now);
    }

    public void Dispose()
    {
        ReleaseHandle();
        GC.SuppressFinalize(this);
    }

    private IntPtr RequireHandle()
    {
        if (_handle == IntPtr.Zero)
        {
            throw new ObjectDisposedException(nameof(KeyrivenCoreBridge));
        }
        return _handle;
    }

    private void ReleaseHandle()
    {
        var handle = Interlocked.Exchange(ref _handle, IntPtr.Zero);
        if (handle != IntPtr.Zero)
        {
            CoreInterop.keyriven_core_free(handle);
        }
    }

    private sealed class CatalogPayload
    {
        public List<CoreApp> Apps { get; set; } = new();
    }

    private sealed class FileIndexPayload
    {
        public List<CoreFile> Files { get; set; } = new();
    }

    private sealed class SearchPayload
    {
        public string Query { get; set; } = string.Empty;
        public List<CoreFile> Files { get; set; } = new();
        public bool FilesReady { get; set; }
        public bool UseIndexedFiles { get; set; }
        public int MaxResults { get; set; }
        public ulong Now { get; set; }
        public string Date { get; set; } = string.Empty;
    }

    private sealed class PersonalizationEnvelope
    {
        public bool Ok { get; set; }
        public CorePersonalization? Personalization { get; set; }
        public string? Error { get; set; }
    }

    private sealed class FavoriteToggleEnvelope
    {
        public bool Ok { get; set; }
        public bool Favorite { get; set; }
        public CorePersonalization? Personalization { get; set; }
        public string? Error { get; set; }
    }

    private sealed class ContextActionsEnvelope
    {
        public bool Ok { get; set; }
        public List<CoreContextAction>? Actions { get; set; }
        public string? Error { get; set; }
    }

    private sealed class ClipboardRecordEnvelope
    {
        public bool Ok { get; set; }
        public bool Recorded { get; set; }
        public string? Reason { get; set; }
        public string? Id { get; set; }
        public string? Error { get; set; }
    }

    private sealed class ClipboardListEnvelope
    {
        public bool Ok { get; set; }
        public bool Enabled { get; set; }
        public bool Paused { get; set; }
        public List<CoreClipboardEntry>? Entries { get; set; }
        public long TotalBytes { get; set; }
        public int MaxEntries { get; set; }
        public int MaxItemBytes { get; set; }
        public int MaxTotalBytes { get; set; }
        public int RetentionDays { get; set; }
        public string? Error { get; set; }
    }

    private sealed class ClipboardDeleteEnvelope
    {
        public bool Ok { get; set; }
        public bool Deleted { get; set; }
        public string? Error { get; set; }
    }

    private sealed class ClipboardCountEnvelope
    {
        public bool Ok { get; set; }
        public int Cleared { get; set; }
        public string? Error { get; set; }
    }

    private sealed class SimpleOkEnvelope
    {
        public bool Ok { get; set; }
        public string? Error { get; set; }
    }
}
