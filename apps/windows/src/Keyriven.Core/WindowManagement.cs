using System.Text.Json;
using System.Text.Json.Serialization;

namespace Keyriven.Core;

public sealed class CoreRect
{
    [JsonPropertyName("x")] public int X { get; set; }
    [JsonPropertyName("y")] public int Y { get; set; }
    [JsonPropertyName("width")] public int Width { get; set; }
    [JsonPropertyName("height")] public int Height { get; set; }
}

public sealed class CoreMonitorInfo
{
    [JsonPropertyName("id")] public string Id { get; set; } = string.Empty;
    [JsonPropertyName("name")] public string Name { get; set; } = string.Empty;
    [JsonPropertyName("frame")] public CoreRect Frame { get; set; } = new();
    [JsonPropertyName("workArea")] public CoreRect WorkArea { get; set; } = new();
    [JsonPropertyName("scaleFactor")] public double ScaleFactor { get; set; } = 1.0;
    [JsonPropertyName("primary")] public bool Primary { get; set; }
}

public sealed class CoreWindowInfo
{
    [JsonPropertyName("id")] public string Id { get; set; } = string.Empty;
    [JsonPropertyName("pid")] public uint? Pid { get; set; }
    [JsonPropertyName("appName")] public string AppName { get; set; } = string.Empty;
    [JsonPropertyName("title")] public string Title { get; set; } = string.Empty;
    [JsonPropertyName("frame")] public CoreRect Frame { get; set; } = new();
    [JsonPropertyName("monitorId")] public string MonitorId { get; set; } = string.Empty;
    [JsonPropertyName("minimized")] public bool Minimized { get; set; }
    [JsonPropertyName("maximized")] public bool Maximized { get; set; }
    [JsonPropertyName("active")] public bool Active { get; set; }
    [JsonPropertyName("normal")] public bool Normal { get; set; } = true;
    [JsonPropertyName("resizable")] public bool Resizable { get; set; } = true;
    [JsonPropertyName("closable")] public bool Closable { get; set; } = true;
    [JsonPropertyName("minimizable")] public bool Minimizable { get; set; } = true;
    [JsonPropertyName("isSelf")] public bool IsSelf { get; set; }
}

public sealed class CoreWindowSnapshot
{
    [JsonPropertyName("windows")] public List<CoreWindowInfo> Windows { get; set; } = new();
    [JsonPropertyName("monitors")] public List<CoreMonitorInfo> Monitors { get; set; } = new();
    [JsonPropertyName("activeWindowId")] public string? ActiveWindowId { get; set; }
    [JsonPropertyName("selfPid")] public uint? SelfPid { get; set; }
    [JsonPropertyName("selfWindowIds")] public List<string> SelfWindowIds { get; set; } = new();
    [JsonPropertyName("physicalCoordinates")] public bool PhysicalCoordinates { get; set; }
}

public sealed class CoreWindowSettings
{
    [JsonPropertyName("enabled")] public bool Enabled { get; set; }
    [JsonPropertyName("shortcuts")] public Dictionary<string, string> Shortcuts { get; set; } = new();
    [JsonPropertyName("includeMinimizedInSwitcher")] public bool IncludeMinimizedInSwitcher { get; set; } = true;
}

public sealed class CoreOperationCapability
{
    [JsonPropertyName("op")] public string Op { get; set; } = string.Empty;
    [JsonPropertyName("status")] public string Status { get; set; } = string.Empty;
    [JsonPropertyName("reason")] public string Reason { get; set; } = string.Empty;
    [JsonPropertyName("guidance")] public string Guidance { get; set; } = string.Empty;
}

public sealed class CoreCapabilityReport
{
    [JsonPropertyName("platform")] public string Platform { get; set; } = string.Empty;
    [JsonPropertyName("sessionType")] public string SessionType { get; set; } = string.Empty;
    [JsonPropertyName("desktop")] public string Desktop { get; set; } = string.Empty;
    [JsonPropertyName("backend")] public string Backend { get; set; } = string.Empty;
    [JsonPropertyName("summary")] public string Summary { get; set; } = string.Empty;
    [JsonPropertyName("setupGuidance")] public string SetupGuidance { get; set; } = string.Empty;
    [JsonPropertyName("operations")] public List<CoreOperationCapability> Operations { get; set; } = new();
}

public sealed class CoreOccupiedShortcut
{
    [JsonPropertyName("chord")] public string Chord { get; set; } = string.Empty;
    [JsonPropertyName("source")] public string Source { get; set; } = string.Empty;
}

public sealed class CorePlannedShortcut
{
    [JsonPropertyName("action")] public string Action { get; set; } = string.Empty;
    [JsonPropertyName("label")] public string Label { get; set; } = string.Empty;
    [JsonPropertyName("binding")] public string Binding { get; set; } = string.Empty;
    [JsonPropertyName("display")] public string Display { get; set; } = string.Empty;
    [JsonPropertyName("gsettings")] public string Gsettings { get; set; } = string.Empty;
    [JsonPropertyName("status")] public string Status { get; set; } = string.Empty;
    [JsonPropertyName("conflictReason")] public string? ConflictReason { get; set; }
}

public sealed class CoreWindowCommandPlan
{
    [JsonPropertyName("kind")] public string Kind { get; set; } = string.Empty;
    [JsonPropertyName("windowId")] public string WindowId { get; set; } = string.Empty;
    [JsonPropertyName("targetFrame")] public CoreRect? TargetFrame { get; set; }
    [JsonPropertyName("targetMonitorId")] public string? TargetMonitorId { get; set; }
    [JsonPropertyName("targetScale")] public double? TargetScale { get; set; }
    [JsonPropertyName("unmaximize")] public bool? Unmaximize { get; set; }
    [JsonPropertyName("unminimize")] public bool? Unminimize { get; set; }
}

public sealed class CoreSwitcherView
{
    [JsonPropertyName("active")] public bool Active { get; set; }
    [JsonPropertyName("selectedIndex")] public int SelectedIndex { get; set; }
    [JsonPropertyName("selectedId")] public string? SelectedId { get; set; }
    [JsonPropertyName("items")] public List<CoreWindowInfo> Items { get; set; } = new();
}

public sealed class CoreSwitcherDecision
{
    [JsonPropertyName("status")] public string Status { get; set; } = string.Empty;
    [JsonPropertyName("windowId")] public string? WindowId { get; set; }
    [JsonPropertyName("reason")] public string? Reason { get; set; }
}

public sealed class CoreWindowContextAction
{
    [JsonPropertyName("id")] public string Id { get; set; } = string.Empty;
    [JsonPropertyName("label")] public string Label { get; set; } = string.Empty;
    [JsonPropertyName("kind")] public string Kind { get; set; } = string.Empty;
    [JsonPropertyName("enabled")] public bool Enabled { get; set; }
    [JsonPropertyName("disabledReason")] public string? DisabledReason { get; set; }
}

public sealed class CoreScoredWindow
{
    [JsonPropertyName("score")] public long Score { get; set; }
    [JsonPropertyName("window")] public CoreWindowInfo Window { get; set; } = new();
}

public sealed class CoreWindowSettingsEnvelope
{
    public CoreWindowSettings Settings { get; set; } = new();
    public CoreWindowSettings Defaults { get; set; } = new();
    public string? Diagnostic { get; set; }
}

/// <summary>Hold-modifier mask derived from the actual bound switcher chord.</summary>
public readonly record struct SwitcherHoldModifiers(bool Ctrl, bool Alt, bool Shift)
{
    public bool IsEmpty => !Ctrl && !Alt && !Shift;
}

/// <summary>
/// Pure switcher release/cancellation policy shared by the WPF coordinator and
/// cross-platform xUnit regression tests. Handles customized chords (including
/// Shift-only bindings) and fast tap-and-release before polling starts.
/// </summary>
public static class SwitcherModifierPolicy
{
    public static SwitcherHoldModifiers HoldModifiersForChord(string? canonicalChord)
    {
        if (string.IsNullOrWhiteSpace(canonicalChord))
        {
            return new SwitcherHoldModifiers(Ctrl: false, Alt: true, Shift: false);
        }
        var parts = canonicalChord
            .ToLowerInvariant()
            .Split('+', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
        if (parts.Length < 2)
        {
            return new SwitcherHoldModifiers(Ctrl: false, Alt: false, Shift: false);
        }
        var ctrl = false;
        var alt = false;
        var shift = false;
        for (var i = 0; i < parts.Length - 1; i++)
        {
            switch (parts[i])
            {
                case "ctrl":
                case "control":
                    ctrl = true;
                    break;
                case "alt":
                case "option":
                    alt = true;
                    break;
                case "shift":
                    shift = true;
                    break;
            }
        }
        // Track base modifiers (Ctrl/Alt) so releasing Shift on a reverse chord
        // (e.g. Ctrl+Alt+Shift+Tab) keeps cycling cleanly; fall back to Shift
        // only for Shift-only custom bindings (e.g. Shift+F12).
        return (ctrl || alt)
            ? new SwitcherHoldModifiers(ctrl, alt, Shift: false)
            : new SwitcherHoldModifiers(Ctrl: false, Alt: false, Shift: shift);
    }

    public static bool ShouldCommit(
        SwitcherHoldModifiers hold,
        bool ctrlDown,
        bool altDown,
        bool shiftDown)
    {
        if (hold.IsEmpty)
        {
            return true;
        }
        return (hold.Ctrl && !ctrlDown)
            || (hold.Alt && !altDown)
            || (hold.Shift && !shiftDown);
    }

    /// <summary>
    /// Deduplicated Escape modifier combinations to register while the switcher
    /// HUD is visible: held chord, held chord + Shift (reverse cycle), and bare Escape.
    /// </summary>
    public static SwitcherHoldModifiers[] EscapeModifierCombinations(SwitcherHoldModifiers hold)
    {
        if (hold.IsEmpty)
        {
            return new[] { hold };
        }
        var combos = new List<SwitcherHoldModifiers>(3);
        foreach (var candidate in new[]
        {
            hold,
            hold with { Shift = true },
            new SwitcherHoldModifiers(Ctrl: false, Alt: false, Shift: false),
        })
        {
            if (!combos.Contains(candidate))
            {
                combos.Add(candidate);
            }
        }
        return combos.ToArray();
    }
}

public sealed partial class KeyrivenCoreBridge
{
    public CoreWindowSettingsEnvelope WmSettingsGet(string platform = "windows")
    {
        var req = JsonSerializer.Serialize(new { platform }, JsonOptions);
        string text;
        lock (_gate)
        {
            text = TakeOwned(CoreInterop.keyriven_core_wm_settings_get(RequireHandle(), req), "Window-management settings are unavailable.");
        }
        var env = JsonSerializer.Deserialize<WmSettingsGetEnvelope>(text, JsonOptions)
            ?? throw new InvalidOperationException("Window-management settings are unavailable.");
        if (!env.Ok || env.Settings is null || env.Defaults is null)
        {
            throw new InvalidOperationException(env.Error ?? "Window-management settings are unavailable.");
        }
        return new CoreWindowSettingsEnvelope
        {
            Settings = env.Settings,
            Defaults = env.Defaults,
            Diagnostic = env.Diagnostic,
        };
    }

    public CoreWindowSettings WmSettingsSet(CoreWindowSettings settings)
    {
        ArgumentNullException.ThrowIfNull(settings);
        var json = JsonSerializer.Serialize(settings, JsonOptions);
        string text;
        lock (_gate)
        {
            text = TakeOwned(CoreInterop.keyriven_core_wm_settings_set(RequireHandle(), json), "Window-management settings could not be saved.");
        }
        var env = JsonSerializer.Deserialize<WmSettingsSetEnvelope>(text, JsonOptions)
            ?? throw new InvalidOperationException("Window-management settings could not be saved.");
        if (!env.Ok || env.Settings is null)
        {
            throw new InvalidOperationException(env.Error ?? "Window-management settings could not be saved.");
        }
        return env.Settings;
    }

    public CoreCapabilityReport WmSetCapabilities(string platform = "windows")
    {
        var req = JsonSerializer.Serialize(new { platform }, JsonOptions);
        string text;
        lock (_gate)
        {
            text = TakeOwned(CoreInterop.keyriven_core_wm_capabilities(RequireHandle(), req), "Window-management capabilities are unavailable.");
        }
        var env = JsonSerializer.Deserialize<WmCapabilitiesEnvelope>(text, JsonOptions)
            ?? throw new InvalidOperationException("Window-management capabilities are unavailable.");
        if (!env.Ok || env.Capabilities is null)
        {
            throw new InvalidOperationException(env.Error ?? "Window-management capabilities are unavailable.");
        }
        return env.Capabilities;
    }

    public int WmSetSnapshot(CoreWindowSnapshot snapshot)
    {
        ArgumentNullException.ThrowIfNull(snapshot);
        var json = JsonSerializer.Serialize(snapshot, JsonOptions);
        string text;
        lock (_gate)
        {
            text = TakeOwned(CoreInterop.keyriven_core_wm_set_snapshot(RequireHandle(), json), "Window snapshot could not be updated.");
        }
        var env = JsonSerializer.Deserialize<WmSnapshotEnvelope>(text, JsonOptions)
            ?? throw new InvalidOperationException("Window snapshot could not be updated.");
        if (!env.Ok)
        {
            throw new InvalidOperationException(env.Error ?? "Window snapshot could not be updated.");
        }
        return env.WindowCount;
    }

    public List<CorePlannedShortcut> WmPlanShortcuts(
        string platform = "windows",
        string? launcherHotkey = null,
        IReadOnlyList<CoreOccupiedShortcut>? occupied = null)
    {
        var req = JsonSerializer.Serialize(new
        {
            platform,
            launcherHotkey,
            occupied = occupied ?? Array.Empty<CoreOccupiedShortcut>(),
        }, JsonOptions);
        string text;
        lock (_gate)
        {
            text = TakeOwned(CoreInterop.keyriven_core_wm_plan_shortcuts(RequireHandle(), req), "Shortcut planning failed.");
        }
        var env = JsonSerializer.Deserialize<WmPlanShortcutsEnvelope>(text, JsonOptions)
            ?? throw new InvalidOperationException("Shortcut planning failed.");
        if (!env.Ok || env.Shortcuts is null)
        {
            throw new InvalidOperationException(env.Error ?? "Shortcut planning failed.");
        }
        return env.Shortcuts;
    }

    public CoreWindowCommandPlan WmPlanAction(string? windowId, string action)
    {
        var req = JsonSerializer.Serialize(new { windowId, action }, JsonOptions);
        string text;
        lock (_gate)
        {
            text = TakeOwned(CoreInterop.keyriven_core_wm_plan_action(RequireHandle(), req), "Window action planning failed.");
        }
        var env = JsonSerializer.Deserialize<WmPlanActionEnvelope>(text, JsonOptions)
            ?? throw new InvalidOperationException("Window action planning failed.");
        if (!env.Ok || env.Plan is null)
        {
            throw new InvalidOperationException(env.Error ?? "Window action planning failed.");
        }
        return env.Plan;
    }

    public (CoreSwitcherView? View, CoreSwitcherDecision? Decision) WmSwitcher(string op, bool reverse = false)
    {
        var req = JsonSerializer.Serialize(new { op, reverse }, JsonOptions);
        string text;
        lock (_gate)
        {
            text = TakeOwned(CoreInterop.keyriven_core_wm_switcher(RequireHandle(), req), "Window switcher failed.");
        }
        var env = JsonSerializer.Deserialize<WmSwitcherEnvelope>(text, JsonOptions)
            ?? throw new InvalidOperationException("Window switcher failed.");
        if (!env.Ok)
        {
            throw new InvalidOperationException(env.Error ?? "Window switcher failed.");
        }
        return (env.View, env.Decision);
    }

    public List<CoreWindowContextAction> WmContextActions(string windowId)
    {
        string text;
        lock (_gate)
        {
            text = TakeOwned(CoreInterop.keyriven_core_wm_context_actions(RequireHandle(), windowId), "Window actions are unavailable.");
        }
        var env = JsonSerializer.Deserialize<WmContextActionsEnvelope>(text, JsonOptions)
            ?? throw new InvalidOperationException("Window actions are unavailable.");
        if (!env.Ok || env.Actions is null)
        {
            throw new InvalidOperationException(env.Error ?? "Window actions are unavailable.");
        }
        return env.Actions;
    }

    public List<CoreScoredWindow> WmSearch(string query, int maxResults = 8)
    {
        var req = JsonSerializer.Serialize(new { query, maxResults }, JsonOptions);
        string text;
        lock (_gate)
        {
            text = TakeOwned(CoreInterop.keyriven_core_wm_search(RequireHandle(), req), "Window search failed.");
        }
        var env = JsonSerializer.Deserialize<WmSearchEnvelope>(text, JsonOptions)
            ?? throw new InvalidOperationException("Window search failed.");
        if (!env.Ok || env.Results is null)
        {
            throw new InvalidOperationException(env.Error ?? "Window search failed.");
        }
        return env.Results;
    }

    private sealed class WmSettingsGetEnvelope
    {
        public bool Ok { get; set; }
        public CoreWindowSettings? Settings { get; set; }
        public CoreWindowSettings? Defaults { get; set; }
        public string? Diagnostic { get; set; }
        public string? Error { get; set; }
    }

    private sealed class WmSettingsSetEnvelope
    {
        public bool Ok { get; set; }
        public CoreWindowSettings? Settings { get; set; }
        public string? Error { get; set; }
    }

    private sealed class WmCapabilitiesEnvelope
    {
        public bool Ok { get; set; }
        public CoreCapabilityReport? Capabilities { get; set; }
        public string? Error { get; set; }
    }

    private sealed class WmSnapshotEnvelope
    {
        public bool Ok { get; set; }
        public int WindowCount { get; set; }
        public string? Error { get; set; }
    }

    private sealed class WmPlanShortcutsEnvelope
    {
        public bool Ok { get; set; }
        public List<CorePlannedShortcut>? Shortcuts { get; set; }
        public string? Error { get; set; }
    }

    private sealed class WmPlanActionEnvelope
    {
        public bool Ok { get; set; }
        public CoreWindowCommandPlan? Plan { get; set; }
        public string? Error { get; set; }
    }

    private sealed class WmSwitcherEnvelope
    {
        public bool Ok { get; set; }
        public CoreSwitcherView? View { get; set; }
        public CoreSwitcherDecision? Decision { get; set; }
        public string? Error { get; set; }
    }

    private sealed class WmContextActionsEnvelope
    {
        public bool Ok { get; set; }
        public List<CoreWindowContextAction>? Actions { get; set; }
        public string? Error { get; set; }
    }

    private sealed class WmSearchEnvelope
    {
        public bool Ok { get; set; }
        public List<CoreScoredWindow>? Results { get; set; }
        public string? Error { get; set; }
    }
}
