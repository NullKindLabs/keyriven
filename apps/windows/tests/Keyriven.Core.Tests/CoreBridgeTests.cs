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

    private static CoreApp TestApp(string id, string name) => new()
    {
        Id = id,
        Name = name,
        Subtitle = "Application",
        IconRef = @"/Applications/" + name + ".app",
        LaunchTarget = @"/Applications/" + name + ".app",
    };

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

    [Fact]
    public void PersonalizationFavoritesAliasesSnippetsAndContextActionsStayLocal()
    {
        using var core = new KeyrivenCoreBridge(_usagePath);
        core.SetCatalog(SampleApps());
        var prefs = new CorePersonalization
        {
            Favorites = new List<CoreFavorite> { new() { Kind = "app", Key = @"C:\Apps\Safari.lnk" } },
            Quicklinks = new List<CoreQuicklink>
            {
                new() { Label = "GitHub", Url = "https://github.com", Alias = "gh" },
            },
            Snippets = new List<CoreSnippet>
            {
                new() { Name = "sig", Text = "Regards {date}" },
            },
            ClipboardEnabled = true,
            ClipboardExclusions = new List<string> { "password=" },
        };
        var saved = core.SetPersonalization(prefs);
        Assert.Equal("gh", saved.Quicklinks[0].Alias);
        Assert.True(saved.ClipboardEnabled);
        Assert.True(File.Exists(Path.Combine(_tempDirectory, "personalization.json")));

        var empty = core.Search(string.Empty, now: 1_760_000_000);
        Assert.Equal("Safari", empty.Results[0].Title);
        Assert.Contains(core.GetPersonalization().Favorites, fav => fav.Kind == "app" && fav.Key == @"C:\Apps\Safari.lnk");

        var alias = core.Search("gh", now: 1_760_000_000);
        Assert.Equal("quicklink", alias.Results[0].Kind);
        Assert.Equal("open_url", alias.Results[0].Action);
        Assert.Equal("https://github.com", alias.Results[0].Value);

        var snippet = core.Search("!sig", now: 1_760_000_000, date: "2026-12-22");
        Assert.Equal("snippet", snippet.Mode);
        Assert.Equal("snippet", snippet.Results[0].Kind);
        Assert.Equal("copy", snippet.Results[0].Action);
        Assert.Equal("Regards 2026-12-22", snippet.Results[0].Value);

        // Quicklink alias, snippet and favorite persist across a fresh session.
        using var reloaded = new KeyrivenCoreBridge(_usagePath);
        reloaded.SetCatalog(SampleApps());
        Assert.Equal("https://github.com", reloaded.Search("gh", now: 1_760_000_000).Results[0].Value);
        Assert.Equal("Regards 2026-12-22", reloaded.Search("!sig", now: 1_760_000_000, date: "2026-12-22").Results[0].Value);

        // Invalid quicklinks are rejected without overwriting valid data.
        var invalid = reloaded.GetPersonalization();
        invalid.Quicklinks.Add(new CoreQuicklink { Label = "Bad", Url = "javascript:alert(1)", Alias = "bad" });
        Assert.Throws<InvalidOperationException>(() => reloaded.SetPersonalization(invalid));
        Assert.Equal("https://github.com", reloaded.GetPersonalization().Quicklinks[0].Url);

        var toggled = reloaded.ToggleFavorite("quicklink", "https://github.com");
        Assert.True(toggled.Favorite);
        Assert.Contains(toggled.Personalization.Favorites, fav => fav.Kind == "quicklink" && fav.Key == "https://github.com");
        var removed = reloaded.ToggleFavorite("quicklink", "https://github.com");
        Assert.False(removed.Favorite);

        // Contextual actions are non-destructive and route-specific.
        var calc = reloaded.Search("= 2+2", now: 1_760_000_000).Results[0];
        var calcActions = KeyrivenCoreBridge.ContextActions(calc, favorite: false);
        Assert.Single(calcActions);
        Assert.Equal("copy", calcActions[0].Kind);
        Assert.Equal("Copy result", calcActions[0].Label);

        var regular = reloaded.Search("safari", now: 1_760_000_000).Results[0];
        var appActions = KeyrivenCoreBridge.ContextActions(regular, favorite: false);
        Assert.Contains(appActions, action => action.Kind == "open_app");
        Assert.Contains(appActions, action => action.Kind == "add_favorite");
        Assert.DoesNotContain(appActions, action => action.Kind is "delete" or "clear" or "run" or "shell");

        reloaded.SetFiles(new[]
        {
            new CoreFile { Path = @"C:\Users\demo\report.pdf", Subtitle = "File · Documents" },
        });
        var file = reloaded.Search("/report", filesReady: true, useIndexedFiles: true, now: 1_760_000_000).Results[0];
        var fileActions = KeyrivenCoreBridge.ContextActions(file, favorite: false);
        Assert.Equal(new[] { "open_file", "reveal_file", "copy_path" }, fileActions.Select(a => a.Kind).ToArray());
    }

    [Fact]
    public void ClipboardHistoryIsOptInBoundedPrivateAndPausable()
    {
        using var core = new KeyrivenCoreBridge(_usagePath);
        var now = (ulong)DateTimeOffset.UtcNow.ToUnixTimeSeconds();
        var disabled = core.ClipboardRecord("hello", "windows", now: now);
        Assert.False(disabled.Recorded);
        Assert.Equal("disabled", disabled.Reason);

        var prefs = core.GetPersonalization();
        prefs.ClipboardEnabled = true;
        prefs.ClipboardExclusions = new List<string> { "password=" };
        core.SetPersonalization(prefs);

        var sensitive = core.ClipboardRecord("secret", "windows", sensitive: true, now: now);
        Assert.False(sensitive.Recorded);
        Assert.Equal("platform-sensitive", sensitive.Reason);
        var excluded = core.ClipboardRecord("password=hunter2", "windows", now: now);
        Assert.Equal("excluded", excluded.Reason);
        var recorded = core.ClipboardRecord("hello clipboard local note", "windows", now: now);
        Assert.True(recorded.Recorded);
        Assert.NotNull(recorded.Id);

        var list = core.ClipboardList("clipboard");
        Assert.True(list.Enabled);
        var row = Assert.Single(list.Entries);
        Assert.Equal("hello clipboard local note", row.Text);
        Assert.False(row.Pinned);
        Assert.True(File.Exists(Path.Combine(_tempDirectory, "clipboard-history.json")));

        core.ClipboardPin(row.Id, true);
        Assert.True(Assert.Single(core.ClipboardList("").Entries).Pinned);

        prefs = core.GetPersonalization();
        prefs.ClipboardPaused = true;
        core.SetPersonalization(prefs);
        var paused = core.ClipboardRecord("while paused", "windows", now: now + 1);
        Assert.Equal("paused", paused.Reason);
        Assert.Single(core.ClipboardList("").Entries);

        // A fresh session reloads pinned history; search in launcher works locally.
        using var reloaded = new KeyrivenCoreBridge(_usagePath);
        Assert.True(reloaded.ClipboardList("").Entries[0].Pinned);
        var search = reloaded.Search("~ clipboard", now: now + 2);
        Assert.Equal("clipboard", search.Mode);
        Assert.Equal("copy", search.Results[0].Action);
        Assert.Equal("hello clipboard local note", search.Results[0].Value);
        var actions = KeyrivenCoreBridge.ContextActions(search.Results[0], favorite: false);
        Assert.Contains(actions, action => action.Kind == "copy");
        Assert.Contains(actions, action => action.Kind == "preview");

        Assert.True(reloaded.ClipboardDelete(row.Id));
        Assert.Empty(reloaded.ClipboardList("").Entries);
        prefs = reloaded.GetPersonalization();
        prefs.ClipboardPaused = false;
        reloaded.SetPersonalization(prefs);
        Assert.True(reloaded.ClipboardRecord("a", "windows", now: now + 3).Recorded);
        Assert.Equal(1, reloaded.ClipboardClear());
        Assert.Empty(reloaded.ClipboardList("").Entries);
    }

    [Fact]
    public void LauncherTextConfigParsesAliasesAndSnippetEscapes()
    {
        var (links, linkError) = LauncherTextConfig.ParseQuicklinks(
            "GitHub | https://github.com | GH\n# comment\nDocs | https://example.com");
        Assert.Null(linkError);
        Assert.Equal(2, links.Count);
        Assert.Equal("gh", links[0].Alias);
        Assert.Equal("", links[1].Alias);
        Assert.Contains("GitHub | https://github.com | gh", LauncherTextConfig.FormatQuicklinks(links));

        var (badLinks, badLinkError) = LauncherTextConfig.ParseQuicklinks("Bad line without pipe");
        Assert.Empty(badLinks);
        Assert.NotNull(badLinkError);

        var (snippets, snippetError) = LauncherTextConfig.ParseSnippets(
            "sig | Best,\\nPrakhar {date}\n# ignored\nnote | a | b");
        Assert.Null(snippetError);
        Assert.Equal(2, snippets.Count);
        Assert.Equal("Best,\nPrakhar {date}", snippets[0].Text);
        Assert.Equal("a | b", snippets[1].Text);
        var round = LauncherTextConfig.ParseSnippets(LauncherTextConfig.FormatSnippets(snippets));
        Assert.Null(round.Error);
        Assert.Equal(snippets[0].Text, round.Items[0].Text);
        Assert.Equal(snippets[1].Text, round.Items[1].Text);
        Assert.NotNull(LauncherTextConfig.ParseSnippets("missing separator").Error);
    }


    [Fact]
    public void ClipboardSensitivityRecognizesPlatformMarkersAndZeroFlags()
    {
        Assert.True(ClipboardSensitivity.IsSensitiveFormatName("ExcludeClipboardContentFromMonitorProcessing"));
        Assert.True(ClipboardSensitivity.IsSensitiveFormatName("Clipboard Viewer Ignore"));
        Assert.True(ClipboardSensitivity.IsSensitiveFormatName("x-kde-passwordManagerHint"));
        Assert.True(ClipboardSensitivity.IsSensitiveFormatName("org.nspasteboard.ConcealedType"));
        Assert.False(ClipboardSensitivity.IsSensitiveFormatName("CF_UNICODETEXT"));
        Assert.False(ClipboardSensitivity.IsSensitiveFormatName("text/plain"));

        var zero = BitConverter.GetBytes(0u);
        var one = BitConverter.GetBytes(1u);
        Assert.True(ClipboardSensitivity.IsZeroDwordFlag("CanIncludeInClipboardHistory", zero));
        Assert.False(ClipboardSensitivity.IsZeroDwordFlag("CanIncludeInClipboardHistory", one));
        Assert.True(ClipboardSensitivity.IsZeroDwordFlag("CanUploadToCloudClipboard", zero));
        Assert.False(ClipboardSensitivity.IsZeroDwordFlag("CanUploadToCloudClipboard", null));
    }

    [Fact]
    public void CommandsUsageRetentionAndClipboardManagementWorkThroughBridge()
    {
        using var core = new KeyrivenCoreBridge(_usagePath);
        core.SetCatalog(new[]
        {
            TestApp("cbm", "CBM"),
            TestApp("snap", "Snap"),
        });
        var now = (ulong)DateTimeOffset.UtcNow.ToUnixTimeSeconds();
        var prefs = core.GetPersonalization();
        prefs.Snippets = new List<CoreSnippet> { new() { Name = "sig", Text = "Regards {date}" } };
        prefs.ClipboardEnabled = true;
        prefs.ClipboardExclusions = new List<string> { "password=" };
        prefs.ClipboardRetentionDays = 1;
        core.SetPersonalization(prefs);

        var cb = core.Search("cb", now: now);
        var command = cb.Results[0];
        Assert.Equal("command:clipboard-history", command.Id);
        Assert.Equal("command", command.Kind);
        Assert.Equal("open_command", command.Action);
        Assert.Equal("~", command.Value);
        var sn = core.Search("sn", now: now);
        Assert.Equal("command:snippets", sn.Results[0].Id);
        Assert.Equal("!", sn.Results[0].Value);
        var existingSnippet = core.Search("!sig", now: now, date: "2026-12-22");
        Assert.Equal("Regards 2026-12-22", existingSnippet.Results[0].Value);

        // Queries starting cb/sn remain normal app searches.
        Assert.Equal("app:cbm", core.Search("cbm", now: now).Results[0].Id);
        Assert.Equal("app:snap", core.Search("snap", now: now).Results[0].Id);
        Assert.DoesNotContain(core.Search("cb report", now: now).Results, row => row.Kind == "command");
        Assert.DoesNotContain(core.Search("sn something", now: now).Results, row => row.Kind == "command");

        // User aliases win over command shortcut.
        prefs = core.GetPersonalization();
        prefs.Quicklinks = new List<CoreQuicklink>
        {
            new() { Label = "CB Link", Url = "https://example.com/cb", Alias = "cb" },
        };
        core.SetPersonalization(prefs);
        var claimed = core.Search("cb", now: now);
        Assert.Equal("quicklink", claimed.Results[0].Kind);
        Assert.DoesNotContain(claimed.Results, row => row.Kind == "command");
        prefs = core.GetPersonalization();
        prefs.Quicklinks = new List<CoreQuicklink>();
        core.SetPersonalization(prefs);

        // Command usage is recorded by result id, bounded, hashed-only, persisted.
        for (var index = 0; index < 12; index++)
        {
            Assert.True(core.RecordUse(command, now));
        }
        var boosted = core.Search("cb", now: now + 10);
        Assert.InRange(boosted.Results[0].Score, 301, 350);
        var rawUsage = File.ReadAllText(_usagePath);
        Assert.DoesNotContain("clipboard-history", rawUsage, StringComparison.Ordinal);
        Assert.DoesNotContain("Regards", rawUsage, StringComparison.Ordinal);
        using var reloaded = new KeyrivenCoreBridge(_usagePath);
        reloaded.SetCatalog(new[] { TestApp("cbm", "CBM") });
        var persistedCommand = reloaded.Search("cb", now: now + 10);
        Assert.InRange(persistedCommand.Results[0].Score, 301, 350);

        // Plain search never leaks clipboard text; commands stay static.
        var unpinned = reloaded.ClipboardRecord("secret clipboard alpha", "windows", now: now);
        Assert.True(unpinned.Recorded);
        var pinned = reloaded.ClipboardRecord("pinned keep note", "windows", now: now + 1);
        Assert.True(pinned.Recorded);
        Assert.NotNull(pinned.Id);
        reloaded.ClipboardPin(pinned.Id!, true);
        var plain = reloaded.Search("secret alpha", now: now + 2);
        Assert.DoesNotContain(plain.Results, row => row.Kind == "clipboard");
        Assert.DoesNotContain(plain.Results, row => row.Value.Contains("secret clipboard", StringComparison.Ordinal) || row.Title.Contains("secret", StringComparison.Ordinal));
        var commandSearch = reloaded.Search("clipboard", now: now + 2);
        Assert.DoesNotContain(commandSearch.Results, row => row.Kind == "clipboard");

        var afterTwoDays = now + 2 * 86_400 + 5;
        var clipRows = reloaded.Search("~", now: afterTwoDays);
        var clipRow = Assert.Single(clipRows.Results);
        Assert.Equal("clipboard:" + pinned.Id, clipRow.Id);
        Assert.True(clipRow.Pinned);
        var list = reloaded.ClipboardList();
        Assert.Equal(1, list.RetentionDays);
        Assert.True(Assert.Single(list.Entries).Pinned);
        var pinnedActions = KeyrivenCoreBridge.ContextActions(clipRow, favorite: false);
        Assert.Contains(pinnedActions, action => action.Kind == "unpin_clipboard");
        Assert.Contains(pinnedActions, action => action.Kind == "delete_clipboard");
        Assert.Contains(pinnedActions, action => action.Kind == "clear_clipboard");
        Assert.DoesNotContain(pinnedActions, action => action.Kind == "pin_clipboard");

        // Clear removes pinned entries and persists; retention preference survives.
        Assert.Equal(1, reloaded.ClipboardClear());
        using var afterClear = new KeyrivenCoreBridge(_usagePath);
        Assert.Equal(1, afterClear.GetPersonalization().ClipboardRetentionDays);
        Assert.Empty(afterClear.ClipboardList().Entries);
        prefs = reloaded.GetPersonalization();
        prefs.ClipboardRetentionDays = 0;
        Assert.Throws<InvalidOperationException>(() => reloaded.SetPersonalization(prefs));
        Assert.Equal(1, reloaded.GetPersonalization().ClipboardRetentionDays);

        // Shortening then extending retention prunes expired entries on disk
        // using the stricter window; they cannot reappear after restart.
        var retentionPrefs = afterClear.GetPersonalization();
        retentionPrefs.ClipboardRetentionDays = 30;
        afterClear.SetPersonalization(retentionPrefs);
        var oldNow = now > 10 * 86_400UL ? now - 10 * 86_400UL : 0UL;
        Assert.True(afterClear.ClipboardRecord("shortened old secret", "windows", now: oldNow).Recorded);
        retentionPrefs.ClipboardRetentionDays = 1;
        afterClear.SetPersonalization(retentionPrefs);
        retentionPrefs.ClipboardRetentionDays = 30;
        afterClear.SetPersonalization(retentionPrefs);
        var rawClipboard = File.ReadAllText(Path.Combine(_tempDirectory, "clipboard-history.json"));
        Assert.DoesNotContain("shortened old secret", rawClipboard, StringComparison.Ordinal);
        using var restarted = new KeyrivenCoreBridge(_usagePath);
        Assert.Equal(30, restarted.GetPersonalization().ClipboardRetentionDays);
        Assert.Empty(restarted.ClipboardList().Entries);
    }

}
