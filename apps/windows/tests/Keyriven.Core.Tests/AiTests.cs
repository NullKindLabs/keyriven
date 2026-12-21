using System.Net;
using System.Net.Http;
using System.Text;
using Keyriven.Core;
using Xunit;

namespace Keyriven.Core.Tests;

public sealed class AiTests : IDisposable
{
    private readonly string _tempDirectory;

    public AiTests()
    {
        _tempDirectory = Path.Combine(
            Path.GetTempPath(),
            "keyriven-ai-tests-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(_tempDirectory);
    }

    public void Dispose()
    {
        try
        {
            if (Directory.Exists(_tempDirectory))
            {
                Directory.Delete(_tempDirectory, recursive: true);
            }
        }
        catch (IOException)
        {
        }
    }

    private sealed class FakeSecretStore : IAiSecretStore
    {
        public string? Stored { get; set; }
        public Exception? LoadError { get; set; }
        public Exception? SaveError { get; set; }
        public Exception? DeleteError { get; set; }
        public int LoadCount { get; private set; }
        public int SaveCount { get; private set; }
        public int DeleteCount { get; private set; }

        public string? LoadKey()
        {
            LoadCount++;
            if (LoadError is not null)
            {
                throw LoadError;
            }
            return Stored;
        }

        public void SaveKey(string key)
        {
            SaveCount++;
            if (SaveError is not null)
            {
                throw SaveError;
            }
            Stored = key;
        }

        public void DeleteKey()
        {
            DeleteCount++;
            if (DeleteError is not null)
            {
                throw DeleteError;
            }
            Stored = null;
        }
    }

    private sealed record CapturedRequest(string Method, string Url, string Authorization, string Body);

    private sealed class MockHttpHandler : HttpMessageHandler
    {
        private readonly Func<HttpRequestMessage, CancellationToken, Task<HttpResponseMessage>> _responder;

        public MockHttpHandler(Func<HttpRequestMessage, CancellationToken, Task<HttpResponseMessage>> responder)
        {
            _responder = responder;
        }

        public List<CapturedRequest> Requests { get; } = new();

        protected override async Task<HttpResponseMessage> SendAsync(
            HttpRequestMessage request,
            CancellationToken cancellationToken)
        {
            var body = request.Content is null
                ? string.Empty
                : await request.Content.ReadAsStringAsync(cancellationToken);
            Requests.Add(new CapturedRequest(
                request.Method.Method,
                request.RequestUri?.ToString() ?? string.Empty,
                request.Headers.Authorization?.ToString() ?? string.Empty,
                body));
            return await _responder(request, cancellationToken);
        }
    }

    private static HttpResponseMessage JsonResponse(HttpStatusCode status, string body) =>
        new(status) { Content = new StringContent(body, Encoding.UTF8, "application/json") };

    [Fact]
    public void RequestTrackerDropsStaleResultsAndPreservesNewerPending()
    {
        var tracker = new AiRequestTracker();
        var first = tracker.Begin();
        Assert.True(tracker.IsPending);
        Assert.True(tracker.IsCurrent(first));
        tracker.Invalidate();
        Assert.False(tracker.IsPending);
        Assert.False(tracker.Complete(first));

        var second = tracker.Begin();
        Assert.NotEqual(first, second);
        Assert.False(tracker.Complete(first));
        Assert.True(tracker.IsPending);
        Assert.True(tracker.IsCurrent(second));
        Assert.True(tracker.Complete(second));
        Assert.False(tracker.IsPending);
        Assert.False(tracker.Complete(second));
    }

    [Fact]
    public void SettingsStorePersistsOnlyNonSecretEndpointAndModel()
    {
        var path = Path.Combine(_tempDirectory, "settings.json");
        var store = new AiSettingsStore(path);
        var defaults = AiSettings.Defaults;
        Assert.Equal(defaults, store.Load());

        store.Save(new AiSettings("https://example.test/v1", "model-x"));
        Assert.Equal(new AiSettings("https://example.test/v1", "model-x"), store.Load());
        var raw = File.ReadAllText(path);
        Assert.Contains("https://example.test/v1", raw, StringComparison.Ordinal);
        Assert.DoesNotContain("apiKey", raw, StringComparison.OrdinalIgnoreCase);
        Assert.DoesNotContain("secret", raw, StringComparison.OrdinalIgnoreCase);
        Assert.Throws<ArgumentException>(() => store.Save(new AiSettings("ftp://bad", "m")));
        Assert.Throws<ArgumentException>(() => store.Save(new AiSettings("https://example.test/v1", " ")));
    }

    [Fact]
    public void UrlAndModelValidationRejectUnsafeValues()
    {
        Assert.Null(AiSettings.ValidateBaseUrl("https://api.example.com/v1"));
        Assert.Null(AiSettings.ValidateBaseUrl("http://127.0.0.1:1234/v1"));
        Assert.NotNull(AiSettings.ValidateBaseUrl("ftp://example.com/v1"));
        Assert.NotNull(AiSettings.ValidateBaseUrl("https://user:pass@example.com/v1"));
        Assert.NotNull(AiSettings.ValidateBaseUrl("https://example.com/v1?x=1"));
        Assert.NotNull(AiSettings.ValidateBaseUrl("https://exa mple.com/v1"));
        Assert.NotNull(AiSettings.ValidateModel(""));
        Assert.NotNull(AiSettings.ValidateModel(new string('x', 201)));
        Assert.Null(AiSettings.ValidateModel("gpt-4o-mini"));
    }

    [Fact]
    public void ConfigResolverPrefersEnvironmentThenOpenAiThenSecureStore()
    {
        var settings = new AiSettings("https://settings.test/v1", "settings-model");
        var secrets = new FakeSecretStore { Stored = "stored-key" };
        var env = new Dictionary<string, string?>
        {
            ["KEYRIVEN_AI_BASE_URL"] = "https://env.test/v1",
            ["KEYRIVEN_AI_MODEL"] = "env-model",
            ["KEYRIVEN_AI_API_KEY"] = "env-key",
            ["OPENAI_API_KEY"] = "openai-key",
        };
        string? Lookup(string name) => env.TryGetValue(name, out var value) ? value : null;

        var fromKeyriven = AiConfigResolver.Resolve(settings, secrets, Lookup);
        Assert.Equal("https://env.test/v1", fromKeyriven.BaseUrl);
        Assert.Equal("env-model", fromKeyriven.Model);
        Assert.Equal("env-key", fromKeyriven.ApiKey);
        Assert.Equal(AiKeySource.KeyrivenEnvironment, fromKeyriven.KeySource);

        env.Remove("KEYRIVEN_AI_API_KEY");
        var fromOpenAi = AiConfigResolver.Resolve(settings, secrets, Lookup);
        Assert.Equal("openai-key", fromOpenAi.ApiKey);
        Assert.Equal(AiKeySource.OpenAiEnvironment, fromOpenAi.KeySource);

        env.Remove("OPENAI_API_KEY");
        env.Remove("KEYRIVEN_AI_BASE_URL");
        env.Remove("KEYRIVEN_AI_MODEL");
        var fromStore = AiConfigResolver.Resolve(settings, secrets, Lookup);
        Assert.Equal("https://settings.test/v1", fromStore.BaseUrl);
        Assert.Equal("settings-model", fromStore.Model);
        Assert.Equal("stored-key", fromStore.ApiKey);
        Assert.Equal(AiKeySource.SecureStore, fromStore.KeySource);

        secrets.Stored = null;
        var missing = AiConfigResolver.Resolve(settings, secrets, Lookup);
        Assert.Null(missing.ApiKey);
        Assert.Equal(AiKeySource.Missing, missing.KeySource);
        Assert.DoesNotContain("stored-key", KeyrivenAi.MissingKeyMessage, StringComparison.Ordinal);
    }

    [Fact]
    public async Task MissingKeyFailsBeforeNetwork()
    {
        var handler = new MockHttpHandler((_, _) => Task.FromResult(JsonResponse(HttpStatusCode.OK, "{}")));
        using var client = new AiClient(handler);
        var config = new AiConfig("https://api.example.test/v1", "mock-model", null, AiKeySource.Missing);
        var error = await Assert.ThrowsAsync<AiException>(() => client.AskAsync("? secret question", config));
        Assert.Contains("No AI API key", error.Message, StringComparison.Ordinal);
        Assert.Empty(handler.Requests);
    }

    [Fact]
    public async Task PostsExpectedRequestAndParsesMockAnswer()
    {
        const string body = "{\"choices\":[{\"message\":{\"role\":\"assistant\",\"content\":\"Mock answer: 4\"}}]}";
        var handler = new MockHttpHandler((_, _) => Task.FromResult(JsonResponse(HttpStatusCode.OK, body)));
        using var client = new AiClient(handler);
        var config = new AiConfig(
            "https://api.example.test/v1/",
            "mock-model",
            "test-key-do-not-leak",
            AiKeySource.SecureStore);
        var answer = await client.AskAsync("? what is 2+2?", config);
        Assert.Equal("Mock answer: 4", answer);
        var request = Assert.Single(handler.Requests);
        Assert.Equal("POST", request.Method);
        Assert.Equal("https://api.example.test/v1/chat/completions", request.Url);
        Assert.Equal("Bearer test-key-do-not-leak", request.Authorization);
        Assert.Contains("\"model\":\"mock-model\"", request.Body, StringComparison.Ordinal);
        Assert.Contains("what is 2+2?", request.Body, StringComparison.Ordinal);
    }

    [Fact]
    public async Task HttpAndParseErrorsNeverLeakKeyOrQuestion()
    {
        var mock = new MockHttpHandler((_, _) => Task.FromResult(
            JsonResponse(HttpStatusCode.Unauthorized, "{\"error\":\"bad key\"}")));
        using var client = new AiClient(mock);
        var config = new AiConfig(
            "https://api.example.test/v1",
            "mock-model",
            "test-key-do-not-leak",
            AiKeySource.SecureStore);
        var httpError = await Assert.ThrowsAsync<AiException>(() => client.AskAsync("? secret question", config));
        Assert.Contains("HTTP 401", httpError.Message, StringComparison.Ordinal);
        Assert.DoesNotContain("test-key-do-not-leak", httpError.Message, StringComparison.Ordinal);
        Assert.DoesNotContain("secret question", httpError.Message, StringComparison.Ordinal);

        using var badClient = new AiClient(new MockHttpHandler((_, _) => Task.FromResult(
            JsonResponse(HttpStatusCode.OK, "not json secret-question test-key-do-not-leak"))));
        var parseError = await Assert.ThrowsAsync<AiException>(() => badClient.AskAsync("? secret question", config));
        Assert.Contains("Unexpected AI response", parseError.Message, StringComparison.Ordinal);
        Assert.DoesNotContain("test-key-do-not-leak", parseError.Message, StringComparison.Ordinal);
        Assert.DoesNotContain("secret question", parseError.Message, StringComparison.Ordinal);
    }

    [Fact]
    public async Task CancellationAndTimeoutAreDistinctReadableFailures()
    {
        var started = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        var handler = new MockHttpHandler(async (_, token) =>
        {
            started.TrySetResult(true);
            await Task.Delay(Timeout.InfiniteTimeSpan, token);
            return JsonResponse(HttpStatusCode.OK, "{}");
        });
        using var client = new AiClient(handler);
        var config = new AiConfig(
            "https://api.example.test/v1",
            "mock-model",
            "test-key-do-not-leak",
            AiKeySource.SecureStore);
        using var cts = new CancellationTokenSource();
        var pending = client.AskAsync("? secret question", config, cts.Token);
        await started.Task;
        cts.Cancel();
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => pending);

        var timeoutHandler = new MockHttpHandler(async (_, token) =>
        {
            await Task.Delay(TimeSpan.FromSeconds(5), token);
            return JsonResponse(HttpStatusCode.OK, "{}");
        });
        using var timeoutClient = new AiClient(timeoutHandler, TimeSpan.FromMilliseconds(50));
        var timeoutError = await Assert.ThrowsAsync<AiException>(
            () => timeoutClient.AskAsync("? secret question", config));
        Assert.Contains("timed out", timeoutError.Message, StringComparison.Ordinal);
        Assert.DoesNotContain("test-key-do-not-leak", timeoutError.Message, StringComparison.Ordinal);
        Assert.DoesNotContain("secret question", timeoutError.Message, StringComparison.Ordinal);
    }

    [Fact]
    public async Task RedirectsAreNotFollowedAndResponsesAreBounded()
    {
        var redirectHandler = new MockHttpHandler((_, _) =>
        {
            var response = new HttpResponseMessage(HttpStatusCode.Found);
            response.Headers.Location = new Uri("https://unrelated.example/v1/chat/completions");
            return Task.FromResult(response);
        });
        using var redirectClient = new AiClient(redirectHandler);
        var config = new AiConfig(
            "https://api.example.test/v1",
            "mock-model",
            "test-key-do-not-leak",
            AiKeySource.SecureStore);
        var redirectError = await Assert.ThrowsAsync<AiException>(
            () => redirectClient.AskAsync("? hi", config));
        Assert.Contains("HTTP 302", redirectError.Message, StringComparison.Ordinal);
        Assert.Single(redirectHandler.Requests);
        Assert.Equal("https://api.example.test/v1/chat/completions", redirectHandler.Requests[0].Url);

        using var defaultHandler = AiClient.CreateDefaultHandler();
        Assert.False(defaultHandler.AllowAutoRedirect);

        var huge = new string('x', AiClient.MaxResponseBytes + 1);
        using var bigClient = new AiClient(new MockHttpHandler((_, _) =>
            Task.FromResult(JsonResponse(HttpStatusCode.OK, huge))));
        var tooLarge = await Assert.ThrowsAsync<AiException>(() => bigClient.AskAsync("? hi", config));
        Assert.Contains("too large", tooLarge.Message, StringComparison.Ordinal);
        Assert.DoesNotContain("test-key-do-not-leak", tooLarge.Message, StringComparison.Ordinal);
    }
}
