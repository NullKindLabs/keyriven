using System.Net;
using System.Net.Http;
using System.Net.Http.Headers;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;

namespace Keyriven.Core;

/// <summary>Readable AI failure that never includes the key, question or body.</summary>
public sealed class AiException : Exception
{
    public AiException(string message) : base(message)
    {
    }
}

public sealed record CoreAiDefaults(string BaseUrl, string Model);

public sealed record CoreAiPrepared(string Question, string Endpoint, string BodyJson, bool GoEndpoint);

/// <summary>
/// Portable BYOK AI shaping exposed by the shared Rust core. No network I/O
/// and no API key enter the core; <see cref="AiClient"/> performs HTTP natively.
/// </summary>
public static class KeyrivenAi
{
    public const string MissingKeyMessage =
        "No AI API key: set KEYRIVEN_AI_API_KEY in the environment or add one in Settings (Keyriven never stores it in plaintext)";

    private static readonly JsonSerializerOptions JsonOptions = new()
    {
        PropertyNameCaseInsensitive = true,
    };

    private sealed class DefaultsEnvelope
    {
        public bool Ok { get; set; }
        public string? BaseUrl { get; set; }
        public string? Model { get; set; }
        public string? Error { get; set; }
    }

    private sealed class PreparedEnvelope
    {
        public bool Ok { get; set; }
        public string? Question { get; set; }
        public string? Endpoint { get; set; }
        public string? BodyJson { get; set; }
        public bool GoEndpoint { get; set; }
        public string? Error { get; set; }
    }

    private sealed class AnswerEnvelope
    {
        public bool Ok { get; set; }
        public string? Answer { get; set; }
        public string? Error { get; set; }
    }

    private sealed class ErrorMessageEnvelope
    {
        public bool Ok { get; set; }
        public string? Message { get; set; }
        public string? Error { get; set; }
    }

    private static string TakeOwned(IntPtr raw, string fallbackError)
    {
        if (raw == IntPtr.Zero)
        {
            throw new AiException(fallbackError);
        }
        try
        {
            return Marshal.PtrToStringUTF8(raw) ?? throw new AiException(fallbackError);
        }
        finally
        {
            CoreInterop.keyriven_core_string_free(raw);
        }
    }

    public static CoreAiDefaults Defaults()
    {
        var text = TakeOwned(CoreInterop.keyriven_core_ai_defaults(), "AI defaults are unavailable");
        DefaultsEnvelope? envelope;
        try
        {
            envelope = JsonSerializer.Deserialize<DefaultsEnvelope>(text, JsonOptions);
        }
        catch (JsonException)
        {
            envelope = null;
        }
        if (envelope is null || !envelope.Ok || string.IsNullOrEmpty(envelope.BaseUrl) || string.IsNullOrEmpty(envelope.Model))
        {
            throw new AiException(envelope?.Error ?? "AI defaults are unavailable");
        }
        return new CoreAiDefaults(envelope.BaseUrl, envelope.Model);
    }

    public static CoreAiPrepared Prepare(string query, string baseUrl, string model)
    {
        var payload = JsonSerializer.Serialize(new { query, baseUrl, model });
        var text = TakeOwned(CoreInterop.keyriven_core_ai_prepare(payload), "AI request could not be prepared");
        PreparedEnvelope? envelope;
        try
        {
            envelope = JsonSerializer.Deserialize<PreparedEnvelope>(text, JsonOptions);
        }
        catch (JsonException)
        {
            envelope = null;
        }
        if (envelope is null || !envelope.Ok)
        {
            throw new AiException(envelope?.Error ?? "AI request could not be prepared");
        }
        if (string.IsNullOrEmpty(envelope.Question) || string.IsNullOrEmpty(envelope.Endpoint) || envelope.BodyJson is null)
        {
            throw new AiException("AI request could not be prepared");
        }
        return new CoreAiPrepared(envelope.Question, envelope.Endpoint, envelope.BodyJson, envelope.GoEndpoint);
    }

    public static string ParseResponse(string body)
    {
        var text = TakeOwned(CoreInterop.keyriven_core_ai_parse_response(body), "Unexpected AI response");
        AnswerEnvelope? envelope;
        try
        {
            envelope = JsonSerializer.Deserialize<AnswerEnvelope>(text, JsonOptions);
        }
        catch (JsonException)
        {
            envelope = null;
        }
        if (envelope is null || !envelope.Ok || envelope.Answer is null)
        {
            throw new AiException(envelope?.Error ?? "Unexpected AI response");
        }
        return envelope.Answer;
    }

    /// <summary>
    /// Safe, bounded HTTP failure description from the shared core. Only short
    /// provider error type/code tokens may be appended; raw body, key, question
    /// and provider message text are never echoed.
    /// </summary>
    public static string HttpErrorMessage(int status, string body)
    {
        var fallback = $"AI provider returned HTTP {status} — check base URL, model and key";
        try
        {
            var normalizedStatus = status < 0 ? 0u : (uint)status;
            var text = TakeOwned(
                CoreInterop.keyriven_core_ai_http_error(normalizedStatus, body ?? string.Empty),
                fallback);
            ErrorMessageEnvelope? envelope;
            try
            {
                envelope = JsonSerializer.Deserialize<ErrorMessageEnvelope>(text, JsonOptions);
            }
            catch (JsonException)
            {
                envelope = null;
            }
            if (envelope is null || !envelope.Ok || string.IsNullOrEmpty(envelope.Message))
            {
                return fallback;
            }
            return envelope.Message;
        }
        catch (Exception)
        {
            return fallback;
        }
    }
}

/// <summary>Non-secret AI endpoint/model settings persisted separately from the key.</summary>
public sealed record AiSettings(string BaseUrl, string Model)
{
    public static AiSettings Defaults
    {
        get
        {
            try
            {
                var defaults = KeyrivenAi.Defaults();
                return new AiSettings(defaults.BaseUrl, defaults.Model);
            }
            catch (Exception)
            {
                return new AiSettings("https://api.openai.com/v1", "gpt-4o-mini");
            }
        }
    }

    public static string? ValidateBaseUrl(string? raw)
    {
        var trimmed = (raw ?? string.Empty).Trim();
        if (trimmed.Length == 0)
        {
            return "AI base URL must not be empty";
        }
        if (trimmed.Any(c => char.IsWhiteSpace(c) || char.IsControl(c)))
        {
            return "AI base URL must not contain whitespace or control characters";
        }
        var schemeIndex = trimmed.IndexOf("://", StringComparison.Ordinal);
        if (schemeIndex < 0)
        {
            return "AI base URL must start with http:// or https://";
        }
        var scheme = trimmed[..schemeIndex];
        if (!scheme.Equals("http", StringComparison.OrdinalIgnoreCase)
            && !scheme.Equals("https", StringComparison.OrdinalIgnoreCase))
        {
            return "AI base URL must start with http:// or https://";
        }
        var rest = trimmed[(schemeIndex + 3)..];
        if (rest.Length == 0)
        {
            return "AI base URL has no valid host";
        }
        var authorityEnd = rest.IndexOfAny(new[] { '/', '?', '#' });
        if (authorityEnd < 0)
        {
            authorityEnd = rest.Length;
        }
        var authority = rest[..authorityEnd];
        if (authority.Length == 0)
        {
            return "AI base URL has no valid host";
        }
        if (authority.Contains('@', StringComparison.Ordinal))
        {
            return "AI base URL must not contain credentials";
        }
        string host;
        if (authority.StartsWith('['))
        {
            var close = authority.IndexOf(']');
            if (close < 0)
            {
                return "AI base URL has no valid host";
            }
            host = authority[1..close];
        }
        else
        {
            var colon = authority.IndexOf(':');
            host = colon >= 0 ? authority[..colon] : authority;
        }
        if (host.Length == 0 || host.Any(c => char.IsWhiteSpace(c) || char.IsControl(c)))
        {
            return "AI base URL has no valid host";
        }
        var tail = rest[authorityEnd..];
        if (tail.Contains('?', StringComparison.Ordinal) || tail.Contains('#', StringComparison.Ordinal))
        {
            return "AI base URL must not include a query or fragment";
        }
        return null;
    }

    public static string? ValidateModel(string? raw)
    {
        var trimmed = (raw ?? string.Empty).Trim();
        if (trimmed.Length == 0)
        {
            return "AI model must not be empty";
        }
        if (Encoding.UTF8.GetByteCount(trimmed) > 200 || trimmed.Any(char.IsControl))
        {
            return "AI model is invalid";
        }
        return null;
    }
}

/// <summary>Persists only base URL and model to settings.json; never the API key.</summary>
public sealed class AiSettingsStore
{
    private static readonly JsonSerializerOptions JsonOptions = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        PropertyNameCaseInsensitive = true,
        WriteIndented = true,
    };

    private sealed class SettingsFile
    {
        public string? BaseUrl { get; set; }
        public string? Model { get; set; }
    }

    private readonly string _path;

    public AiSettingsStore(string? path = null)
    {
        _path = path ?? DefaultPath();
    }

    public string Path => _path;

    public static string DefaultPath()
    {
        var baseDirectory = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
        if (string.IsNullOrWhiteSpace(baseDirectory))
        {
            baseDirectory = System.IO.Path.GetTempPath();
        }
        return System.IO.Path.Combine(baseDirectory, "Keyriven", "settings.json");
    }

    public AiSettings Load()
    {
        var fallback = AiSettings.Defaults;
        try
        {
            if (!File.Exists(_path))
            {
                return fallback;
            }
            var file = JsonSerializer.Deserialize<SettingsFile>(File.ReadAllText(_path), JsonOptions);
            if (file is null)
            {
                return fallback;
            }
            var baseUrl = (file.BaseUrl ?? string.Empty).Trim();
            var model = (file.Model ?? string.Empty).Trim();
            return new AiSettings(
                baseUrl.Length == 0 ? fallback.BaseUrl : baseUrl,
                model.Length == 0 ? fallback.Model : model);
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or JsonException)
        {
            return fallback;
        }
    }

    public void Save(AiSettings settings)
    {
        ArgumentNullException.ThrowIfNull(settings);
        var baseUrl = settings.BaseUrl.Trim();
        var model = settings.Model.Trim();
        var baseError = AiSettings.ValidateBaseUrl(baseUrl);
        if (baseError is not null)
        {
            throw new ArgumentException(baseError, nameof(settings));
        }
        var modelError = AiSettings.ValidateModel(model);
        if (modelError is not null)
        {
            throw new ArgumentException(modelError, nameof(settings));
        }
        var directory = System.IO.Path.GetDirectoryName(_path);
        if (!string.IsNullOrEmpty(directory))
        {
            Directory.CreateDirectory(directory);
        }
        var payload = JsonSerializer.Serialize(new SettingsFile { BaseUrl = baseUrl, Model = model }, JsonOptions);
        var temporary = _path + "." + Environment.ProcessId + ".tmp";
        File.WriteAllText(temporary, payload);
        File.Move(temporary, _path, overwrite: true);
    }
}

/// <summary>Secure OS key storage abstraction (Credential Manager on Windows; fake in tests).</summary>
public interface IAiSecretStore
{
    string? LoadKey();
    void SaveKey(string key);
    void DeleteKey();
}

/// <summary>
/// Stores the API key as a generic credential in Windows Credential Manager.
/// Secrets are never written to settings/caches, logs or error messages.
/// </summary>
public sealed class AiCredentialStore : IAiSecretStore
{
    public const string TargetName = "Keyriven.AI.ApiKey";
    private const uint CredTypeGeneric = 1;
    private const uint CredPersistLocalMachine = 2;
    private const int ErrorNotFound = 1168;
    private const int MaxBlobBytes = 2560;

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct Credential
    {
        public uint Flags;
        public uint Type;
        [MarshalAs(UnmanagedType.LPWStr)] public string TargetName;
        [MarshalAs(UnmanagedType.LPWStr)] public string? Comment;
        public long LastWritten;
        public uint CredentialBlobSize;
        public IntPtr CredentialBlob;
        public uint Persist;
        public uint AttributeCount;
        public IntPtr Attributes;
        [MarshalAs(UnmanagedType.LPWStr)] public string? TargetAlias;
        [MarshalAs(UnmanagedType.LPWStr)] public string UserName;
    }

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CredWriteW(ref Credential credential, uint flags);

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CredReadW(string targetName, uint type, out IntPtr credential);

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CredDeleteW(string targetName, uint type, uint flags);

    [DllImport("advapi32.dll")]
    private static extern void CredFree(IntPtr buffer);

    private static void EnsureWindows()
    {
        if (!OperatingSystem.IsWindows())
        {
            throw new PlatformNotSupportedException("Windows Credential Manager is only available on Windows.");
        }
    }

    public string? LoadKey()
    {
        EnsureWindows();
        if (!CredReadW(TargetName, CredTypeGeneric, out var pointer))
        {
            var error = Marshal.GetLastWin32Error();
            if (error == ErrorNotFound)
            {
                return null;
            }
            throw new InvalidOperationException(
                $"Could not read the AI key from Windows Credential Manager (error {error}).");
        }
        try
        {
            var credential = Marshal.PtrToStructure<Credential>(pointer);
            if (credential.CredentialBlob == IntPtr.Zero || credential.CredentialBlobSize == 0)
            {
                return null;
            }
            var bytes = new byte[(int)credential.CredentialBlobSize];
            Marshal.Copy(credential.CredentialBlob, bytes, 0, (int)credential.CredentialBlobSize);
            try
            {
                return Encoding.Unicode.GetString(bytes).TrimEnd('\0');
            }
            finally
            {
                Array.Clear(bytes, 0, bytes.Length);
            }
        }
        finally
        {
            CredFree(pointer);
        }
    }

    public void SaveKey(string key)
    {
        EnsureWindows();
        if (string.IsNullOrWhiteSpace(key))
        {
            throw new ArgumentException("AI API key must not be empty.", nameof(key));
        }
        var bytes = Encoding.Unicode.GetBytes(key.Trim());
        if (bytes.Length > MaxBlobBytes)
        {
            Array.Clear(bytes, 0, bytes.Length);
            throw new ArgumentException("AI API key is too long for Windows Credential Manager.", nameof(key));
        }
        var blob = Marshal.AllocHGlobal(bytes.Length);
        try
        {
            Marshal.Copy(bytes, 0, blob, bytes.Length);
            var credential = new Credential
            {
                Flags = 0,
                Type = CredTypeGeneric,
                TargetName = TargetName,
                Comment = null,
                LastWritten = 0,
                CredentialBlobSize = (uint)bytes.Length,
                CredentialBlob = blob,
                Persist = CredPersistLocalMachine,
                AttributeCount = 0,
                Attributes = IntPtr.Zero,
                TargetAlias = null,
                UserName = "Keyriven",
            };
            if (!CredWriteW(ref credential, 0))
            {
                var error = Marshal.GetLastWin32Error();
                throw new InvalidOperationException(
                    $"Could not store the AI key securely in Windows Credential Manager (error {error}).");
            }
        }
        finally
        {
            Array.Clear(bytes, 0, bytes.Length);
            Marshal.FreeHGlobal(blob);
        }
    }

    public void DeleteKey()
    {
        EnsureWindows();
        if (!CredDeleteW(TargetName, CredTypeGeneric, 0))
        {
            var error = Marshal.GetLastWin32Error();
            if (error != ErrorNotFound)
            {
                throw new InvalidOperationException(
                    $"Could not remove the AI key from Windows Credential Manager (error {error}).");
            }
        }
    }
}

/// <summary>
/// Captures the AI-related environment once at startup, then removes secret
/// variables from the process environment so child processes launched by the
/// app (for example opened files/apps via ShellExecute) never inherit API keys.
/// </summary>
public static class AiRuntimeEnvironment
{
    private static readonly string[] SecretNames =
    {
        "KEYRIVEN_AI_API_KEY",
        "OPENAI_API_KEY",
    };

    private static readonly Lazy<Dictionary<string, string>> Snapshot = new(() =>
    {
        var values = new Dictionary<string, string>(StringComparer.Ordinal);
        foreach (System.Collections.DictionaryEntry entry in Environment.GetEnvironmentVariables())
        {
            if (entry.Key is string key && entry.Value is string value)
            {
                values[key] = value;
            }
        }
        foreach (var name in SecretNames)
        {
            Environment.SetEnvironmentVariable(name, null);
        }
        return values;
    });

    public static void Prepare()
    {
        _ = Snapshot.Value;
    }

    public static string? Lookup(string name)
    {
        return Snapshot.Value.TryGetValue(name, out var value) ? value : null;
    }
}

public enum AiKeySource
{
    KeyrivenEnvironment,
    OpenAiEnvironment,
    SecureStore,
    Missing,
}

public sealed record AiConfig(string BaseUrl, string Model, string? ApiKey, AiKeySource KeySource);

public static class AiConfigResolver
{
    public static AiConfig Resolve(
        AiSettings settings,
        IAiSecretStore secretStore,
        Func<string, string?>? environment = null)
    {
        ArgumentNullException.ThrowIfNull(settings);
        ArgumentNullException.ThrowIfNull(secretStore);
        environment ??= Environment.GetEnvironmentVariable;
        string? EnvValue(string name)
        {
            var value = environment(name);
            return string.IsNullOrWhiteSpace(value) ? null : value;
        }
        var defaults = AiSettings.Defaults;
        var baseUrl = EnvValue("KEYRIVEN_AI_BASE_URL")
            ?? (string.IsNullOrWhiteSpace(settings.BaseUrl) ? defaults.BaseUrl : settings.BaseUrl);
        var model = EnvValue("KEYRIVEN_AI_MODEL")
            ?? (string.IsNullOrWhiteSpace(settings.Model) ? defaults.Model : settings.Model);
        if (EnvValue("KEYRIVEN_AI_API_KEY") is { } key)
        {
            return new AiConfig(baseUrl, model, key, AiKeySource.KeyrivenEnvironment);
        }
        if (EnvValue("OPENAI_API_KEY") is { } openAiKey)
        {
            return new AiConfig(baseUrl, model, openAiKey, AiKeySource.OpenAiEnvironment);
        }
        try
        {
            if (secretStore.LoadKey() is { Length: > 0 } stored)
            {
                return new AiConfig(baseUrl, model, stored, AiKeySource.SecureStore);
            }
        }
        catch (Exception)
        {
            // A locked/unavailable key store behaves as no stored key; env keys still work.
        }
        return new AiConfig(baseUrl, model, null, AiKeySource.Missing);
    }
}

/// <summary>Portable stale-result tracker mirroring the Rust/Swift policy.</summary>
public sealed class AiRequestTracker
{
    private ulong _generation;
    private ulong? _pending;

    public bool IsPending => _pending.HasValue;

    public ulong Begin()
    {
        var next = NextGeneration();
        _pending = next;
        return next;
    }

    public void Invalidate()
    {
        _ = NextGeneration();
        _pending = null;
    }

    public bool IsCurrent(ulong generation) => _pending == generation && generation == _generation;

    public bool Complete(ulong generation)
    {
        if (!IsCurrent(generation))
        {
            return false;
        }
        _pending = null;
        return true;
    }

    private ulong NextGeneration()
    {
        _generation++;
        if (_generation == 0)
        {
            _generation = 1;
        }
        return _generation;
    }
}

/// <summary>
/// Async, cancellable BYOK client. Portable request/response shaping comes from
/// the shared Rust core; HTTP and the API key stay native. Redirects are never
/// followed, responses are bounded, and errors never echo the key/question.
/// </summary>
public sealed class AiClient : IDisposable
{
    public const int MaxResponseBytes = 256 * 1024;
    public const int MaxErrorBodyBytes = 8 * 1024;
    /// Documented client identification sent only to the official OpenCode Go
    /// Chat Completions endpoint (mirrors shared Rust `USER_AGENT`).
    public const string UserAgent = "Keyriven/0.1.0";
    public const string GoSessionHeader = "x-opencode-session";
    public static readonly TimeSpan DefaultTimeout = TimeSpan.FromSeconds(30);

    private readonly HttpClient _httpClient;
    private readonly TimeSpan _timeout;
    /// One opaque random ID per app session/conversation boundary; reused for
    /// Go requests from this client and never persisted or logged.
    private readonly string _goSessionId;

    public AiClient(HttpMessageHandler? handler = null, TimeSpan? timeout = null)
    {
        var effectiveHandler = handler ?? CreateDefaultHandler();
        _httpClient = new HttpClient(effectiveHandler, disposeHandler: true)
        {
            Timeout = Timeout.InfiniteTimeSpan,
        };
        _timeout = timeout ?? DefaultTimeout;
        _goSessionId = Guid.NewGuid().ToString("N");
    }

    public static HttpClientHandler CreateDefaultHandler() => new()
    {
        AllowAutoRedirect = false,
        UseCookies = false,
        AutomaticDecompression = DecompressionMethods.None,
    };

    private static async Task<string> ReadBoundedErrorBodyAsync(
        HttpResponseMessage response,
        CancellationToken cancellationToken)
    {
        if (response.Content is null)
        {
            return string.Empty;
        }
        try
        {
            using var stream = await response.Content.ReadAsStreamAsync(cancellationToken).ConfigureAwait(false);
            using var memory = new MemoryStream();
            var buffer = new byte[4096];
            while (true)
            {
                var read = await stream.ReadAsync(buffer.AsMemory(0, buffer.Length), cancellationToken)
                    .ConfigureAwait(false);
                if (read <= 0)
                {
                    break;
                }
                if (memory.Length + read > MaxErrorBodyBytes)
                {
                    return string.Empty;
                }
                memory.Write(buffer, 0, read);
            }
            return Encoding.UTF8.GetString(memory.ToArray());
        }
        catch (IOException)
        {
            return string.Empty;
        }
        catch (HttpRequestException)
        {
            return string.Empty;
        }
    }

    public async Task<string> AskAsync(string query, AiConfig config, CancellationToken cancellationToken = default)
    {
        ArgumentNullException.ThrowIfNull(config);
        if (string.IsNullOrWhiteSpace(config.ApiKey))
        {
            throw new AiException(KeyrivenAi.MissingKeyMessage);
        }
        var prepared = KeyrivenAi.Prepare(query, config.BaseUrl, config.Model);
        if (!Uri.TryCreate(prepared.Endpoint, UriKind.Absolute, out var endpoint)
            || (endpoint.Scheme != Uri.UriSchemeHttp && endpoint.Scheme != Uri.UriSchemeHttps))
        {
            throw new AiException("AI base URL has no valid host");
        }

        using var request = new HttpRequestMessage(HttpMethod.Post, endpoint);
        request.Headers.Authorization = new AuthenticationHeaderValue("Bearer", config.ApiKey);
        request.Headers.Accept.Add(new MediaTypeWithQualityHeaderValue("application/json"));
        if (prepared.GoEndpoint)
        {
            request.Headers.UserAgent.ParseAdd(UserAgent);
            request.Headers.TryAddWithoutValidation(GoSessionHeader, _goSessionId);
        }
        request.Content = new StringContent(prepared.BodyJson, Encoding.UTF8, "application/json");
        using var timeoutCts = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
        timeoutCts.CancelAfter(_timeout);

        HttpResponseMessage response;
        try
        {
            response = await _httpClient.SendAsync(
                request,
                HttpCompletionOption.ResponseHeadersRead,
                timeoutCts.Token).ConfigureAwait(false);
        }
        catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
        {
            throw;
        }
        catch (OperationCanceledException)
        {
            throw new AiException("AI request failed: timed out after 30s");
        }
        catch (Exception ex) when (ex is HttpRequestException or IOException)
        {
            throw new AiException("AI request failed: could not reach provider");
        }

        using (response)
        {
            var status = (int)response.StatusCode;
            if (status < 200 || status > 299)
            {
                string errorBody;
                try
                {
                    errorBody = await ReadBoundedErrorBodyAsync(response, timeoutCts.Token)
                        .ConfigureAwait(false);
                }
                catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
                {
                    throw;
                }
                catch (OperationCanceledException)
                {
                    throw new AiException("AI request failed: timed out after 30s");
                }
                throw new AiException(KeyrivenAi.HttpErrorMessage(status, errorBody));
            }
            try
            {
                using var stream = await response.Content.ReadAsStreamAsync(timeoutCts.Token).ConfigureAwait(false);
                using var memory = new MemoryStream();
                var buffer = new byte[8192];
                while (true)
                {
                    var read = await stream.ReadAsync(buffer.AsMemory(0, buffer.Length), timeoutCts.Token)
                        .ConfigureAwait(false);
                    if (read <= 0)
                    {
                        break;
                    }
                    if (memory.Length + read > MaxResponseBytes)
                    {
                        throw new AiException("Unexpected AI response: response is too large");
                    }
                    memory.Write(buffer, 0, read);
                }
                var body = Encoding.UTF8.GetString(memory.ToArray());
                return KeyrivenAi.ParseResponse(body);
            }
            catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
            {
                throw;
            }
            catch (OperationCanceledException)
            {
                throw new AiException("AI request failed: timed out after 30s");
            }
            catch (IOException)
            {
                throw new AiException("AI request failed: could not reach provider");
            }
        }
    }

    public void Dispose()
    {
        _httpClient.Dispose();
        GC.SuppressFinalize(this);
    }
}
