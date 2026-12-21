using System.Runtime.InteropServices;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace Keyriven.Core;

/// <summary>
/// Managed wrapper around the single shared Rust launcher core. All routing,
/// calculator evaluation, fuzzy ranking, frecency persistence and hint text are
/// produced in Rust; this class only marshals JSON across the C ABI.
/// </summary>
public sealed class KeyrivenCoreBridge : IDisposable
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
        ulong? now = null)
    {
        var payload = new SearchPayload
        {
            Query = query,
            Files = files?.ToList() ?? new List<CoreFile>(),
            FilesReady = filesReady,
            UseIndexedFiles = useIndexedFiles,
            MaxResults = maxResults,
            Now = now ?? (ulong)DateTimeOffset.UtcNow.ToUnixTimeSeconds(),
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

    public bool RecordUse(string kind, string value, ulong? now = null)
    {
        if (kind is not ("app" or "file") || string.IsNullOrEmpty(value))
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
        return RecordUse(result.Kind, result.Value, now);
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
    }
}
