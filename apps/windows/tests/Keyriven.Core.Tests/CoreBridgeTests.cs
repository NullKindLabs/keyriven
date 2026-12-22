using Keyriven.Core;
using Xunit;

namespace Keyriven.Core.Tests;

/// <summary>
/// Integration tests that load the real shared Rust static/shared library
/// through CoreInterop. Set KEYRIVEN_CORE_LIBRARY or place keyriven_core beside the
/// test binaries.
/// </summary>
public sealed class CoreBridgeTests : IDisposable
{
    private readonly string _tempDirectory;
    private readonly string _usagePath;

    public CoreBridgeTests()
    {
        _tempDirectory = Path.Combine(
            Path.GetTempPath(),
            "keyriven-core-tests-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(_tempDirectory);
        _usagePath = Path.Combine(_tempDirectory, "usage.json");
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

    private static List<CoreApp> SampleApps() => new()
    {
        new CoreApp
        {
            Id = "safari",
            Name = "Safari",
            Subtitle = "Application",
            Keywords = new List<string> { "browser", "web" },
            IconRef = @"C:\Apps\Safari.lnk",
            LaunchTarget = @"C:\Apps\Safari.lnk",
        },
        new CoreApp
        {
            Id = "notes",
            Name = "Notes",
            Subtitle = "Application",
            Keywords = new List<string> { "memo" },
            IconRef = @"C:\Apps\Notes.lnk",
            LaunchTarget = @"C:\Apps\Notes.lnk",
        },
        new CoreApp
        {
            Id = "calculator",
            Name = "Calculator",
            Subtitle = "Application",
            Keywords = new List<string> { "math" },
            IconRef = @"C:\Apps\Calculator.lnk",
            LaunchTarget = @"C:\Apps\Calculator.lnk",
        },
    };

    [Fact]
    public void VersionReportsSharedCoreAndJsonLinesContract()
    {
        var version = KeyrivenCoreBridge.Version;
        Assert.Contains("keyriven-core", version, StringComparison.Ordinal);
        Assert.Contains("jsonl-protocol-1", version, StringComparison.Ordinal);
    }

    [Fact]
    public void CalculatorAndUnsupportedPrefixesComeFromRustCore()
    {
        using var core = new KeyrivenCoreBridge();
        core.SetCatalog(SampleApps());

        var calc = core.Search("= 2+2", now: 1_760_000_000);
        Assert.Equal("calculator", calc.Mode);
        var result = Assert.Single(calc.Results);
        Assert.Equal("4", result.Title);
        Assert.Equal("4", result.Value);
        Assert.Equal("calculator", result.Kind);
        Assert.Equal("copy", result.Action);
        Assert.True(result.Actionable);
        Assert.Null(calc.FileQuery);

        var shell = core.Search("> echo nope", now: 1_760_000_000);
        Assert.Equal("hint", shell.Mode);
        Assert.Null(shell.FileQuery);
        var hint = Assert.Single(shell.Results);
        Assert.Equal("hint", hint.Kind);
        Assert.Equal("none", hint.Action);
        Assert.False(hint.Actionable);
        Assert.Equal(string.Empty, hint.Value);

        foreach (var query in new[] { "@tool {}" })
        {
            var blocked = core.Search(query, now: 1_760_000_000);
            Assert.Equal("hint", blocked.Mode);
            Assert.Null(blocked.FileQuery);
            Assert.All(blocked.Results, row => Assert.False(row.Actionable));
        }

        var ai = core.Search("? what is 2+2", now: 1_760_000_000);
        Assert.Equal("ai", ai.Mode);
        Assert.Null(ai.FileQuery);
        var aiRow = Assert.Single(ai.Results);
        Assert.Equal("ai", aiRow.Kind);
        Assert.Equal("ask_ai", aiRow.Action);
        Assert.True(aiRow.Actionable);
        Assert.Equal("what is 2+2", aiRow.Value);

        var bare = core.Search("?", now: 1_760_000_000);
        Assert.Equal("hint", bare.Mode);
        Assert.False(Assert.Single(bare.Results).Actionable);

        var defaults = KeyrivenAi.Defaults();
        Assert.False(string.IsNullOrWhiteSpace(defaults.BaseUrl));
        Assert.Equal("gpt-4o-mini", defaults.Model);
        var prepared = KeyrivenAi.Prepare("? what is 2+2?", "https://api.example.test/v1/", "mock-model");
        Assert.Equal("what is 2+2?", prepared.Question);
        Assert.Equal("https://api.example.test/v1/chat/completions", prepared.Endpoint);
        Assert.False(prepared.GoEndpoint);
        Assert.Contains("mock-model", prepared.BodyJson, StringComparison.Ordinal);
        Assert.Contains("what is 2+2?", prepared.BodyJson, StringComparison.Ordinal);
        var goPrepared = KeyrivenAi.Prepare(
            "? hello",
            "https://opencode.ai/inference/go/openai/v1",
            "deepseek-v4.1-flash");
        Assert.True(goPrepared.GoEndpoint);
        var answer = KeyrivenAi.ParseResponse(
            "{\"choices\":[{\"message\":{\"role\":\"assistant\",\"content\":\"  Mock answer: 4  \"}}]}");
        Assert.Equal("Mock answer: 4", answer);
        var failure = Assert.Throws<AiException>(() => KeyrivenAi.ParseResponse("not json secret-question"));
        Assert.DoesNotContain("secret-question", failure.Message, StringComparison.Ordinal);
        var diagnostic = KeyrivenAi.HttpErrorMessage(
            400,
            "{\"error\":{\"type\":\"invalid_request_error\",\"code\":\"missing_required_parameter\",\"message\":\"secret question test-key\"}}");
        Assert.Contains("HTTP 400", diagnostic, StringComparison.Ordinal);
        Assert.Contains("type: invalid_request_error", diagnostic, StringComparison.Ordinal);
        Assert.Contains("code: missing_required_parameter", diagnostic, StringComparison.Ordinal);
        Assert.DoesNotContain("secret question", diagnostic, StringComparison.Ordinal);
        Assert.DoesNotContain("test-key", diagnostic, StringComparison.Ordinal);
        Assert.Throws<AiException>(() => KeyrivenAi.Prepare("?", "", ""));
    }

    [Fact]
    public void RankingFrecencyAndPrivacyAreOwnedByRustCore()
    {
        using var core = new KeyrivenCoreBridge(_usagePath);
        core.SetCatalog(SampleApps());

        var ranked = core.Search("cal", now: 1_760_000_000);
        Assert.Equal("Calculator", ranked.Results[0].Title);
        Assert.Equal("launch_app", ranked.Results[0].Action);
        Assert.Equal(@"C:\Apps\Calculator.lnk", ranked.Results[0].Value);

        var initial = core.Search(string.Empty, now: 1_760_000_000);
        Assert.Equal("Calculator", initial.Results[0].Title);

        var notes = core.Search("memo", now: 1_760_000_000).Results[0];
        Assert.Equal("Notes", notes.Title);
        Assert.True(core.RecordUse(notes, 1_760_000_000));

        var frecent = core.Search(string.Empty, now: 1_760_000_000);
        Assert.Equal("Notes", frecent.Results[0].Title);
        Assert.True(frecent.Results[0].Score > frecent.Results[1].Score);

        var rawUsage = File.ReadAllText(_usagePath);
        Assert.DoesNotContain("Notes", rawUsage, StringComparison.Ordinal);
        Assert.DoesNotContain(@"C:\Apps", rawUsage, StringComparison.Ordinal);
        Assert.Contains("entries", rawUsage, StringComparison.Ordinal);
    }

    [Fact]
    public void FileSearchSupportsEphemeralCandidatesAndCachedIndex()
    {
        using var core = new KeyrivenCoreBridge();
        core.SetCatalog(SampleApps());

        var pending = core.Search("report", files: Array.Empty<CoreFile>(), filesReady: false, now: 1_760_000_000);
        Assert.Equal("launcher", pending.Mode);
        Assert.Equal("report", pending.FileQuery);
        Assert.False(pending.FilesReady);
        Assert.False(Assert.Single(pending.Results).Actionable);

        var files = new[]
        {
            new CoreFile { Path = @"C:\Users\demo\Documents\report-final.pdf", Subtitle = "File · Documents" },
            new CoreFile { Path = @"C:\Users\demo\Documents\unrelated.txt", Subtitle = "File · Documents" },
        };
        var ready = core.Search("report", files: files, filesReady: true, now: 1_760_000_000);
        Assert.True(ready.FilesReady);
        Assert.Equal("report-final.pdf", ready.Results[0].Title);
        Assert.Equal("file", ready.Results[0].Kind);
        Assert.Equal("open_file", ready.Results[0].Action);
        Assert.Equal(@"C:\Users\demo\Documents\report-final.pdf", ready.Results[0].Value);
        Assert.DoesNotContain(ready.Results, row => row.Title == "unrelated.txt");

        var slash = core.Search("/report", files: files, filesReady: true, now: 1_760_000_000);
        Assert.Equal("file_only", slash.Mode);
        Assert.Equal("report", slash.FileQuery);
        Assert.All(slash.Results, row => Assert.Equal("file", row.Kind));

        core.SetFiles(files);
        var indexed = core.Search("report", filesReady: true, useIndexedFiles: true, now: 1_760_000_000);
        Assert.Equal(@"C:\Users\demo\Documents\report-final.pdf", indexed.Results[0].Value);

        // File frecency is keyed by a hash and moves the selected file up.
        var tieFiles = new[]
        {
            new CoreFile { Path = @"C:\Users\demo\a\notes.txt", Subtitle = "File · a" },
            new CoreFile { Path = @"C:\Users\demo\b\notes.txt", Subtitle = "File · b" },
        };
        core.SetFiles(tieFiles);
        var tied = core.Search("notes.txt", filesReady: true, useIndexedFiles: true, now: 1_760_000_000);
        Assert.Equal(@"C:\Users\demo\a\notes.txt", tied.Results[0].Value);
        Assert.True(core.RecordUse("file", @"C:\Users\demo\b\notes.txt", 1_760_000_000));
        var reordered = core.Search("notes.txt", filesReady: true, useIndexedFiles: true, now: 1_760_000_000);
        Assert.Equal(@"C:\Users\demo\b\notes.txt", reordered.Results[0].Value);
        Assert.True(reordered.Results[0].Score > reordered.Results[1].Score);
    }

    [Fact]
    public void DisposedAndInvalidUsageKindsAreHandledSafely()
    {
        var core = new KeyrivenCoreBridge();
        Assert.False(core.RecordUse("calculator", "4", 1_760_000_000));
        Assert.False(core.RecordUse("app", string.Empty, 1_760_000_000));
        core.Dispose();
        Assert.Throws<ObjectDisposedException>(() => core.Search("= 1+1"));
        Assert.False(core.RecordUse("app", "x"));
        core.Dispose();
    }
}
