using System.Text.Json;
using Keyriven.Core;

namespace Keyriven.App;

internal sealed class SmokeCheck
{
    public string Name { get; set; } = string.Empty;
    public bool Ok { get; set; }
    public string Detail { get; set; } = string.Empty;
}

internal sealed class SmokeReport
{
    public bool Ok { get; set; }
    public string Platform { get; set; } = "Windows";
    public string Version { get; set; } = string.Empty;
    public int AppCount { get; set; }
    public List<SmokeCheck> Checks { get; set; } = new();
}

/// <summary>
/// Headless packaged-app smoke checks for `Keyriven.exe --smoke`. Exercises the
/// bundled keyriven_core.dll, Start Menu discovery and cache round-trips without
/// creating windows or touching live usage/settings. Writes JSON to the path
/// after `--smoke-report`.
/// </summary>
internal static class SmokeChecks
{
    public static bool TryRun(string[] args, out int exitCode)
    {
        exitCode = 0;
        if (!args.Contains("--smoke", StringComparer.Ordinal))
        {
            return false;
        }

        string? reportPath = null;
        for (var index = 0; index + 1 < args.Length; index++)
        {
            if (args[index] == "--smoke-report")
            {
                reportPath = args[index + 1];
            }
        }

        var checks = new List<SmokeCheck>();
        void Check(string name, bool ok, string detail)
        {
            checks.Add(new SmokeCheck { Name = name, Ok = ok, Detail = detail });
        }

        var version = string.Empty;
        var appCount = 0;
        var tempDirectory = Path.Combine(
            Path.GetTempPath(),
            "keyriven-windows-smoke-" + Guid.NewGuid().ToString("N"));

        try
        {
            Directory.CreateDirectory(tempDirectory);
            version = KeyrivenCoreBridge.Version;
            Check(
                "core_version",
                version.Contains("keyriven-core", StringComparison.Ordinal)
                    && version.Contains("jsonl-protocol-1", StringComparison.Ordinal),
                version);

            using var core = new KeyrivenCoreBridge(Path.Combine(tempDirectory, "usage.json"));
            var synthetic = new[]
            {
                SyntheticApp("calc", "Calculator", "math"),
                SyntheticApp("notes", "Notes", "memo"),
            };
            core.SetCatalog(synthetic);

            var calc = core.Search("= 6*7", now: 1_760_000_000);
            Check(
                "core_calculator",
                calc.Results.Count > 0
                    && calc.Results[0].Title == "42"
                    && calc.Results[0].Action == "copy",
                calc.Results.FirstOrDefault()?.Title ?? "no result");

            var blocked = core.Search("> echo should-not-run", now: 1_760_000_000);
            Check(
                "core_shell_blocked",
                blocked.Mode == "hint"
                    && blocked.FileQuery is null
                    && blocked.Results.All(row => !row.Actionable),
                blocked.Results.FirstOrDefault()?.Title ?? "no result");

            var aiRouting = core.Search("? what is 2+2", now: 1_760_000_000);
            var aiBare = core.Search("?", now: 1_760_000_000);
            Check(
                "core_ai_routing",
                aiRouting.Mode == "ai"
                    && aiRouting.FileQuery is null
                    && aiRouting.Results.Count == 1
                    && aiRouting.Results[0].Kind == "ai"
                    && aiRouting.Results[0].Action == "ask_ai"
                    && aiRouting.Results[0].Actionable
                    && aiRouting.Results[0].Value == "what is 2+2"
                    && aiBare.Mode == "hint"
                    && aiBare.Results.All(row => !row.Actionable),
                aiRouting.Results.FirstOrDefault()?.Title ?? "no result");

            var aiDefaults = KeyrivenAi.Defaults();
            var aiPrepared = KeyrivenAi.Prepare("? what is 2+2?", aiDefaults.BaseUrl, aiDefaults.Model);
            var aiAnswer = KeyrivenAi.ParseResponse(
                "{\"choices\":[{\"message\":{\"role\":\"assistant\",\"content\":\"  Mock answer: 4  \"}}]}");
            Check(
                "ai_prepare_parse_offline",
                aiPrepared.Endpoint == aiDefaults.BaseUrl + "/chat/completions"
                    && aiPrepared.BodyJson.Contains(aiDefaults.Model, StringComparison.Ordinal)
                    && aiPrepared.BodyJson.Contains("what is 2+2?", StringComparison.Ordinal)
                    && aiAnswer == "Mock answer: 4",
                aiPrepared.Endpoint);

            var ranked = core.Search("calc", now: 1_760_000_000);
            Check(
                "core_app_ranking",
                ranked.Results.FirstOrDefault()?.Title == "Calculator"
                    && ranked.Results.FirstOrDefault()?.Action == "launch_app",
                ranked.Results.FirstOrDefault()?.Title ?? "no result");

            core.SetFiles(new[]
            {
                new CoreFile
                {
                    Path = Path.Combine(tempDirectory, "report.pdf"),
                    Subtitle = "File · Documents",
                },
                new CoreFile
                {
                    Path = Path.Combine(tempDirectory, "notes.txt"),
                    Subtitle = "File · Documents",
                },
            });
            var fileResult = core.Search(
                "report",
                filesReady: true,
                useIndexedFiles: true,
                now: 1_760_000_000);
            Check(
                "core_file_ranking",
                fileResult.Results.FirstOrDefault()?.Title == "report.pdf"
                    && fileResult.Results.FirstOrDefault()?.Action == "open_file",
                fileResult.Results.FirstOrDefault()?.Title ?? "no result");

            if (ranked.Results.Count > 0)
            {
                var picked = ranked.Results[0];
                var recorded = core.RecordUse(picked, 1_760_000_000);
                var frecent = core.Search(
                    string.Empty,
                    filesReady: true,
                    useIndexedFiles: true,
                    now: 1_760_000_000);
                Check(
                    "core_frecency_roundtrip",
                    recorded && frecent.Results.FirstOrDefault()?.Value == picked.Value,
                    frecent.Results.FirstOrDefault()?.Title ?? "no result");
            }

            var apps = AppCatalog.Scan();
            appCount = apps.Count;
            var roots = AppCatalog.ApplicationDirectories();
            Check(
                "native_start_menu_discovery",
                apps.Count > 0,
                $"discovered {apps.Count} shortcuts from {roots.Count} Start Menu roots");

            core.SetCatalog(apps.Select(app => app.ToCoreApp()));
            if (apps.Count > 0)
            {
                var first = apps[0];
                var realSearch = core.Search(first.Name, now: 1_760_000_000);
                Check(
                    "native_app_ranking",
                    realSearch.Results.Any(row => row.Kind == "app"),
                    realSearch.Results.FirstOrDefault()?.Title ?? "no result");
            }

            var appsCachePath = Path.Combine(tempDirectory, "apps-cache.json");
            var appsSaved = AppCatalog.SaveCache(appsCachePath, apps);
            var appsLoaded = AppCatalog.LoadCache(appsCachePath);
            Check(
                "native_app_cache_roundtrip",
                appsSaved && appsLoaded is not null && appsLoaded.Count == apps.Count,
                $"cached {appsLoaded?.Count ?? 0} of {apps.Count} apps");

            var filesCachePath = Path.Combine(tempDirectory, "files-cache.json");
            var cacheFiles = new List<CoreFile>
            {
                new() { Path = Path.Combine(tempDirectory, "report.pdf"), Subtitle = "File · Documents" },
            };
            var filesSaved = FileIndex.SaveCache(filesCachePath, cacheFiles);
            var filesLoaded = FileIndex.LoadCache(filesCachePath);
            Check(
                "native_file_cache_roundtrip",
                filesSaved && filesLoaded is not null && filesLoaded.Count == cacheFiles.Count,
                $"cached {filesLoaded?.Count ?? 0} of {cacheFiles.Count} files");
        }
        catch (Exception ex)
        {
            Check("smoke_exception", false, ex.GetType().Name + ": " + ex.Message);
        }
        finally
        {
            try
            {
                if (Directory.Exists(tempDirectory))
                {
                    Directory.Delete(tempDirectory, recursive: true);
                }
            }
            catch (Exception)
            {
            }
        }

        var ok = checks.Count > 0 && checks.All(check => check.Ok);
        var report = new SmokeReport
        {
            Ok = ok,
            Platform = "Windows",
            Version = version,
            AppCount = appCount,
            Checks = checks,
        };
        var json = JsonSerializer.Serialize(
            report,
            new JsonSerializerOptions
            {
                WriteIndented = true,
                PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
            });
        if (!string.IsNullOrEmpty(reportPath))
        {
            try
            {
                File.WriteAllText(reportPath, json);
            }
            catch (Exception)
            {
            }
        }

        exitCode = ok ? 0 : 1;
        return true;
    }

    private static CoreApp SyntheticApp(string id, string name, string keyword) => new()
    {
        Id = id,
        Name = name,
        Subtitle = "Application",
        Keywords = new List<string> { keyword },
        IconRef = @"C:\Apps\" + name + ".lnk",
        LaunchTarget = @"C:\Apps\" + name + ".lnk",
    };
}
