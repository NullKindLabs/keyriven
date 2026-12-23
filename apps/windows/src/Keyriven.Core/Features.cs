namespace Keyriven.Core;

/// <summary>Local favorite reference (kind: app/quicklink/snippet).</summary>
public sealed class CoreFavorite
{
    public string Kind { get; set; } = string.Empty;
    public string Key { get; set; } = string.Empty;
}

public sealed class CoreQuicklink
{
    public string Label { get; set; } = string.Empty;
    public string Url { get; set; } = string.Empty;
    public string Alias { get; set; } = string.Empty;
}

public sealed class CoreSnippet
{
    public string Name { get; set; } = string.Empty;
    public string Text { get; set; } = string.Empty;
}

/// <summary>Locally persisted favorites, quicklinks/aliases, snippets and clipboard preferences.</summary>
public sealed class CorePersonalization
{
    public List<CoreFavorite> Favorites { get; set; } = new();
    public List<CoreQuicklink> Quicklinks { get; set; } = new();
    public List<CoreSnippet> Snippets { get; set; } = new();
    public bool ClipboardEnabled { get; set; }
    public bool ClipboardPaused { get; set; }
    public List<string> ClipboardExclusions { get; set; } = new();
    public int ClipboardRetentionDays { get; set; } = 7;
}

public sealed class CoreContextAction
{
    public string Id { get; set; } = string.Empty;
    public string Label { get; set; } = string.Empty;
    public string Kind { get; set; } = string.Empty;
}

public sealed class CoreClipboardEntry
{
    public string Id { get; set; } = string.Empty;
    public string Text { get; set; } = string.Empty;
    public bool Pinned { get; set; }
    public ulong CreatedAt { get; set; }
    public string Source { get; set; } = string.Empty;
}

public sealed class CoreClipboardList
{
    public bool Enabled { get; set; }
    public bool Paused { get; set; }
    public List<CoreClipboardEntry> Entries { get; set; } = new();
    public long TotalBytes { get; set; }
    public int MaxEntries { get; set; }
    public int MaxItemBytes { get; set; }
    public int MaxTotalBytes { get; set; }
    public int RetentionDays { get; set; }
}

public sealed class CoreClipboardRecordOutcome
{
    public bool Recorded { get; set; }
    public string? Reason { get; set; }
    public string? Id { get; set; }

    public string Message => Recorded
        ? "Captured clipboard text"
        : Reason switch
        {
            "disabled" => "Clipboard history is off",
            "paused" => "Clipboard capture is paused",
            "platform-sensitive" => "Clipboard content is marked sensitive; not captured",
            "excluded" => "Clipboard text matched an exclusion",
            "too_large" => "Clipboard text is too large to save",
            "empty" or "not_text" => "Clipboard has no plain text",
            "bounds" => "Clipboard history is full of pinned items",
            _ => "Clipboard text was not captured",
        };
}

public sealed class CoreFavoriteToggleResult
{
    public bool Favorite { get; set; }
    public CorePersonalization Personalization { get; set; } = new();
}

/// <summary>Local quicklink/snippet configuration parsing shared by the Settings window.</summary>
public static class LauncherTextConfig
{
    public static (List<CoreQuicklink> Items, string? Error) ParseQuicklinks(string text)
    {
        var items = new List<CoreQuicklink>();
        var lines = (text ?? string.Empty).Replace("\r\n", "\n").Replace('\r', '\n').Split('\n');
        for (var index = 0; index < lines.Length; index++)
        {
            var line = lines[index].Trim();
            if (line.Length == 0 || line.StartsWith('#'))
            {
                continue;
            }
            var parts = line.Split('|').Select(part => part.Trim()).ToArray();
            if (parts.Length is not (2 or 3))
            {
                return (new List<CoreQuicklink>(), $"Line {index + 1}: quicklink must be 'Label | https://example.com' or 'Label | URL | alias'");
            }
            if (parts[0].Length == 0)
            {
                return (new List<CoreQuicklink>(), $"Line {index + 1}: quicklink label is empty");
            }
            items.Add(new CoreQuicklink
            {
                Label = parts[0],
                Url = parts[1],
                Alias = parts.Length == 3 ? parts[2].ToLowerInvariant() : string.Empty,
            });
        }
        return (items, null);
    }

    public static string FormatQuicklinks(IEnumerable<CoreQuicklink> quicklinks) =>
        string.Join("\n", quicklinks.Select(link => string.IsNullOrEmpty(link.Alias)
            ? $"{link.Label} | {link.Url}"
            : $"{link.Label} | {link.Url} | {link.Alias}"));

    public static string EscapeSnippetText(string text)
    {
        var builder = new System.Text.StringBuilder(text.Length);
        foreach (var ch in text)
        {
            switch (ch)
            {
                case '\\': builder.Append("\\\\"); break;
                case '\n': builder.Append("\\n"); break;
                case '\t': builder.Append("\\t"); break;
                default: builder.Append(ch); break;
            }
        }
        return builder.ToString();
    }

    public static string UnescapeSnippetText(string text)
    {
        var builder = new System.Text.StringBuilder(text.Length);
        for (var index = 0; index < text.Length; index++)
        {
            var ch = text[index];
            if (ch == '\\' && index + 1 < text.Length)
            {
                var next = text[++index];
                switch (next)
                {
                    case 'n': builder.Append('\n'); break;
                    case 't': builder.Append('\t'); break;
                    case '\\': builder.Append('\\'); break;
                    default:
                        builder.Append('\\');
                        builder.Append(next);
                        break;
                }
            }
            else
            {
                builder.Append(ch);
            }
        }
        return builder.ToString();
    }

    public static (List<CoreSnippet> Items, string? Error) ParseSnippets(string text)
    {
        var items = new List<CoreSnippet>();
        var lines = (text ?? string.Empty).Replace("\r\n", "\n").Replace('\r', '\n').Split('\n');
        for (var index = 0; index < lines.Length; index++)
        {
            var line = lines[index].Trim();
            if (line.Length == 0 || line.StartsWith('#'))
            {
                continue;
            }
            var pipe = line.IndexOf('|');
            if (pipe < 0)
            {
                return (new List<CoreSnippet>(), $"Line {index + 1}: snippet must be 'name | text'");
            }
            var name = line[..pipe].Trim().ToLowerInvariant();
            var rawText = line[(pipe + 1)..].Trim();
            if (name.Length == 0)
            {
                return (new List<CoreSnippet>(), $"Line {index + 1}: snippet name is empty");
            }
            if (rawText.Length == 0)
            {
                return (new List<CoreSnippet>(), $"Line {index + 1}: snippet text is empty");
            }
            items.Add(new CoreSnippet { Name = name, Text = UnescapeSnippetText(rawText) });
        }
        return (items, null);
    }

    public static string FormatSnippets(IEnumerable<CoreSnippet> snippets) =>
        string.Join("\n", snippets.Select(snippet => $"{snippet.Name} | {EscapeSnippetText(snippet.Text)}"));
}

/// <summary>Portable clipboard sensitivity hints shared by native capture code.</summary>
public static class ClipboardSensitivity
{
    public static bool IsSensitiveFormatName(string formatName)
    {
        var normalized = (formatName ?? string.Empty).ToLowerInvariant();
        return normalized.Contains("excludeclipboardcontentfrommonitorprocessing", StringComparison.Ordinal)
            || normalized.Contains("clipboard viewer ignore", StringComparison.Ordinal)
            || normalized.Contains("password", StringComparison.Ordinal)
            || normalized.Contains("secret", StringComparison.Ordinal)
            || normalized.Contains("concealed", StringComparison.Ordinal);
    }

    public static bool IsZeroDwordFlag(string formatName, byte[]? bytes) =>
        formatName.Equals("CanIncludeInClipboardHistory", StringComparison.OrdinalIgnoreCase)
            || formatName.Equals("CanUploadToCloudClipboard", StringComparison.OrdinalIgnoreCase)
                ? bytes is { Length: >= 4 } && BitConverter.ToUInt32(bytes, 0) == 0
                : false;
}
