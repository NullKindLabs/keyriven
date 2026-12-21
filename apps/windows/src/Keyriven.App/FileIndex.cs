using System.Text.Json;
using Keyriven.Core;

namespace Keyriven.App;

/// <summary>
/// Bounded, background-built file index for Desktop, Documents and Downloads.
/// The native side only discovers paths; ranking and frecency use the shared
/// Rust core. Results are cached so the first search after launch is instant.
/// </summary>
public static class FileIndex
{
    public const int CacheVersion = 1;
    public const int MaxFiles = 12000;
    public const int MaxDepth = 4;
    private static readonly HashSet<string> ExcludedDirectories = new(StringComparer.OrdinalIgnoreCase)
    {
        "node_modules", ".git", "target", "bin", "obj", ".cache", ".venv", "venv", "__pycache__", "AppData",
    };

    private static readonly JsonSerializerOptions JsonOptions = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        PropertyNameCaseInsensitive = true,
    };

    public static List<(string Path, string Label)> Roots()
    {
        var roots = new List<(string Path, string Label)>();
        void Add(string? path, string label)
        {
            if (string.IsNullOrWhiteSpace(path) || !Directory.Exists(path))
            {
                return;
            }
            var full = Path.GetFullPath(path);
            if (roots.All(existing => !existing.Path.Equals(full, StringComparison.OrdinalIgnoreCase)))
            {
                roots.Add((full, label));
            }
        }

        Add(Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory), "Desktop");
        Add(Environment.GetFolderPath(Environment.SpecialFolder.MyDocuments), "Documents");
        var profile = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
        if (!string.IsNullOrWhiteSpace(profile))
        {
            Add(Path.Combine(profile, "Downloads"), "Downloads");
        }
        return roots;
    }

    public static List<CoreFile> Scan(int maxFiles = MaxFiles, int maxDepth = MaxDepth)
    {
        var files = new List<CoreFile>();
        var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach (var (rootPath, rootLabel) in Roots())
        {
            var stack = new Stack<(string Directory, int Depth)>();
            stack.Push((rootPath, 0));
            while (stack.Count > 0 && files.Count < maxFiles)
            {
                var (directory, depth) = stack.Pop();
                FileSystemInfo[] entries;
                try
                {
                    entries = new DirectoryInfo(directory).GetFileSystemInfos();
                }
                catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
                {
                    continue;
                }

                foreach (var entry in entries)
                {
                    if (files.Count >= maxFiles)
                    {
                        break;
                    }
                    FileAttributes attributes;
                    try
                    {
                        attributes = entry.Attributes;
                    }
                    catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
                    {
                        continue;
                    }
                    if (entry.Name.StartsWith('.')
                        || (attributes & FileAttributes.Hidden) != 0
                        || (attributes & FileAttributes.System) != 0
                        || (attributes & FileAttributes.ReparsePoint) != 0)
                    {
                        continue;
                    }

                    if ((attributes & FileAttributes.Directory) != 0)
                    {
                        if (depth < maxDepth && !ExcludedDirectories.Contains(entry.Name))
                        {
                            stack.Push((entry.FullName, depth + 1));
                        }
                        continue;
                    }

                    if (string.IsNullOrWhiteSpace(entry.Extension)
                        || entry.Extension.Equals(".tmp", StringComparison.OrdinalIgnoreCase)
                        || entry.Extension.Equals(".lnk", StringComparison.OrdinalIgnoreCase))
                    {
                        continue;
                    }
                    if (!seen.Add(entry.FullName))
                    {
                        continue;
                    }

                    var relativeDirectory = Path.GetRelativePath(rootPath, Path.GetDirectoryName(entry.FullName) ?? rootPath);
                    var subtitle = relativeDirectory is "" or "."
                        ? "File · " + rootLabel
                        : "File · " + rootLabel + "/" + relativeDirectory.Replace('\\', '/');
                    files.Add(new CoreFile { Path = entry.FullName, Subtitle = subtitle });
                }
            }
        }
        files.Sort((left, right) => string.Compare(left.Path, right.Path, StringComparison.OrdinalIgnoreCase));
        return files;
    }

    public static List<CoreFile>? LoadCache(string path)
    {
        try
        {
            if (!File.Exists(path))
            {
                return null;
            }
            var cache = JsonSerializer.Deserialize<FileCache>(File.ReadAllText(path), JsonOptions);
            if (cache is null || cache.Version != CacheVersion)
            {
                return null;
            }
            return cache.Files;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or JsonException)
        {
            return null;
        }
    }

    public static bool SaveCache(string path, IReadOnlyList<CoreFile> files)
    {
        try
        {
            var directory = Path.GetDirectoryName(path);
            if (!string.IsNullOrEmpty(directory))
            {
                Directory.CreateDirectory(directory);
            }
            var payload = JsonSerializer.Serialize(
                new FileCache { Version = CacheVersion, Files = files.ToList() },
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

    private sealed class FileCache
    {
        public int Version { get; set; }
        public List<CoreFile> Files { get; set; } = new();
    }
}
