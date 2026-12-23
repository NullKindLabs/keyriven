using System.Text.Json.Serialization;

namespace Keyriven.Core;

/// <summary>Native-discovered application sent to the Rust ranker.</summary>
public sealed class CoreApp
{
    [JsonPropertyName("id")] public string Id { get; set; } = string.Empty;
    [JsonPropertyName("name")] public string Name { get; set; } = string.Empty;
    [JsonPropertyName("subtitle")] public string Subtitle { get; set; } = string.Empty;
    [JsonPropertyName("keywords")] public List<string> Keywords { get; set; } = new();
    [JsonPropertyName("iconRef")] public string IconRef { get; set; } = string.Empty;
    [JsonPropertyName("launchTarget")] public string LaunchTarget { get; set; } = string.Empty;
}

/// <summary>Native-supplied file candidate or cached index entry.</summary>
public sealed class CoreFile
{
    [JsonPropertyName("path")] public string Path { get; set; } = string.Empty;
    [JsonPropertyName("subtitle")] public string Subtitle { get; set; } = string.Empty;
}

/// <summary>One row returned by the shared core. Text and ordering are final.</summary>
public sealed class CoreResult
{
    [JsonPropertyName("id")] public string Id { get; set; } = string.Empty;
    [JsonPropertyName("kind")] public string Kind { get; set; } = string.Empty;
    [JsonPropertyName("title")] public string Title { get; set; } = string.Empty;
    [JsonPropertyName("subtitle")] public string Subtitle { get; set; } = string.Empty;
    [JsonPropertyName("action")] public string Action { get; set; } = string.Empty;
    [JsonPropertyName("value")] public string Value { get; set; } = string.Empty;
    [JsonPropertyName("iconRef")] public string IconRef { get; set; } = string.Empty;
    [JsonPropertyName("score")] public long Score { get; set; }
    [JsonPropertyName("actionable")] public bool Actionable { get; set; }
    [JsonPropertyName("pinned")] public bool? Pinned { get; set; }
}

/// <summary>Result envelope for one query from the core.</summary>
public sealed class CoreSearchResponse
{
    [JsonPropertyName("mode")] public string Mode { get; set; } = string.Empty;
    [JsonPropertyName("query")] public string Query { get; set; } = string.Empty;
    [JsonPropertyName("results")] public List<CoreResult> Results { get; set; } = new();
    [JsonPropertyName("fileQuery")] public string? FileQuery { get; set; }
    [JsonPropertyName("filesReady")] public bool FilesReady { get; set; }
    [JsonPropertyName("error")] public string? Error { get; set; }

    [JsonIgnore]
    public bool IsError => Mode == "error" || !string.IsNullOrEmpty(Error);
}
