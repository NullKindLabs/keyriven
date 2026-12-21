using System.Text.Json;
using Keyriven.Core;

namespace Keyriven.App;

/// <summary>Native-discovered application shortcut. Discovery and icons are native.</summary>
public sealed class NativeApp
{
    public string Id { get; set; } = string.Empty;
    public string Name { get; set; } = string.Empty;
    public string Subtitle { get; set; } = "Application";
    public List<string> Keywords { get; set; } = new();
    public string IconRef { get; set; } = string.Empty;
    public string LaunchTarget { get; set; } = string.Empty;

    public CoreApp ToCoreApp() => new()
    {
        Id = Id,
        Name = Name,
        Subtitle = Subtitle,
        Keywords = new List<string>(Keywords),
        IconRef = IconRef,
        LaunchTarget = LaunchTarget,
    };
}

/// <summary>
/// Discovers Start Menu shortcuts and caches the catalog for instant startup.
/// Matching and ranking are performed by the shared Rust core.
/// </summary>
public static class AppCatalog
{
    public const int CacheVersion = 1;
    private static readonly JsonSerializerOptions JsonOptions = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        PropertyNameCaseInsensitive = true,
    };

    public static string DataDirectory()
    {
        var baseDirectory = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
        if (string.IsNullOrWhiteSpace(baseDirectory))
        {
            baseDirectory = Path.GetTempPath();
        }
        return Path.Combine(baseDirectory, "Keyriven");
    }

    public static string UsagePath() => Path.Combine(DataDirectory(), "usage.json");
    public static string AppsCachePath() => Path.Combine(DataDirectory(), "apps-cache.json");
    public static string FilesCachePath() => Path.Combine(DataDirectory(), "files-cache.json");

    public static List<string> ApplicationDirectories()
    {
        var roots = new List<string>();
        var userStartMenu = Environment.GetFolderPath(Environment.SpecialFolder.StartMenu);
        var commonStartMenu = Environment.GetFolderPath(Environment.SpecialFolder.CommonStartMenu);
        if (!string.IsNullOrWhiteSpace(userStartMenu))
        {
            roots.Add(Path.Combine(userStartMenu, "Programs"));
        }
        if (!string.IsNullOrWhiteSpace(commonStartMenu))
        {
            roots.Add(Path.Combine(commonStartMenu, "Programs"));
        }
        return roots
            .Where(Directory.Exists)
            .Distinct(StringComparer.OrdinalIgnoreCase)
            .ToList();
    }

    public static List<NativeApp> Scan()
    {
        var apps = new Dictionary<string, NativeApp>(StringComparer.OrdinalIgnoreCase);
        foreach (var root in ApplicationDirectories())
        {
            IEnumerable<string> files;
            try
            {
                files = Directory.EnumerateFiles(root, "*", SearchOption.AllDirectories);
            }
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
            {
                continue;
            }

            try
            {
                foreach (var file in files)
                {
                    var extension = Path.GetExtension(file);
                    if (!extension.Equals(".lnk", StringComparison.OrdinalIgnoreCase)
                        && !extension.Equals(".exe", StringComparison.OrdinalIgnoreCase))
                    {
                        continue;
                    }

                    var name = Path.GetFileNameWithoutExtension(file).Trim();
                    if (name.Length == 0
                        || name.Contains("Uninstall", StringComparison.OrdinalIgnoreCase)
                        || name.Contains("Readme", StringComparison.OrdinalIgnoreCase))
                    {
                        continue;
                    }

                    var directory = Path.GetDirectoryName(file) ?? string.Empty;
                    var relativeDirectory = Path.GetRelativePath(root, directory);
                    if (relativeDirectory.Split(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar)
                        .Any(part => part.Equals("Startup", StringComparison.OrdinalIgnoreCase)))
                    {
                        continue;
                    }

                    var keywords = new List<string>();
                    if (!string.IsNullOrEmpty(relativeDirectory) && relativeDirectory != ".")
                    {
                        foreach (var part in relativeDirectory.Split(
                                     new[] { Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar },
                                     StringSplitOptions.RemoveEmptyEntries))
                        {
                            keywords.Add(part);
                        }
                    }
                    keywords.AddRange(name.Split(' ', StringSplitOptions.RemoveEmptyEntries)
                        .Where(word => word.Length > 2));
                    var distinctKeywords = keywords
                        .Distinct(StringComparer.OrdinalIgnoreCase)
                        .Take(16)
                        .ToList();

                    apps[file] = new NativeApp
                    {
                        Id = file,
                        Name = name,
                        Subtitle = "Application",
                        Keywords = distinctKeywords,
                        IconRef = file,
                        LaunchTarget = file,
                    };
                }
            }
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
            {
                // Unreadable Start Menu subfolders never abort the whole catalog.
            }
        }

        return apps.Values
            .OrderBy(app => app.Name, StringComparer.OrdinalIgnoreCase)
            .ThenBy(app => app.Id, StringComparer.OrdinalIgnoreCase)
            .ToList();
    }

    public static List<NativeApp>? LoadCache(string path)
    {
        try
        {
            if (!File.Exists(path))
            {
                return null;
            }
            var cache = JsonSerializer.Deserialize<AppCache>(File.ReadAllText(path), JsonOptions);
            if (cache is null || cache.Version != CacheVersion)
            {
                return null;
            }
            return cache.Apps;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or JsonException)
        {
            return null;
        }
    }

    public static bool SaveCache(string path, IReadOnlyList<NativeApp> apps)
    {
        try
        {
            var directory = Path.GetDirectoryName(path);
            if (!string.IsNullOrEmpty(directory))
            {
                Directory.CreateDirectory(directory);
            }
            var payload = JsonSerializer.Serialize(
                new AppCache { Version = CacheVersion, Apps = apps.ToList() },
                JsonOptions);
            var temporary = path + "." + Environment.ProcessId + ".tmp";
            File.WriteAllText(temporary, payload);
            File.Move(temporary, path, overwrite: true);
            return true;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            return false;
        }
    }

    private sealed class AppCache
    {
        public int Version { get; set; }
        public List<NativeApp> Apps { get; set; } = new();
    }
}
