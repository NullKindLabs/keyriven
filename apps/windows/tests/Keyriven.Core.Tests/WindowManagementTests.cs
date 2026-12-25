using Keyriven.Core;
using Xunit;

namespace Keyriven.Core.Tests;

public sealed class WindowManagementTests
{
    [Fact]
    public void WindowManagementRoundtripAndTitlePrivacy()
    {
        var dir = Path.Combine(Path.GetTempPath(), "keyriven-wm-win-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        try
        {
            using var core = new KeyrivenCoreBridge(Path.Combine(dir, "usage.json"));
            var caps = core.WmSetCapabilities("windows");
            Assert.Equal("windows", caps.Platform);
            Assert.All(caps.Operations, op => Assert.Equal("supported", op.Status));

            var env = core.WmSettingsGet("windows");
            Assert.False(env.Settings.Enabled);
            Assert.Equal("ctrl+alt+tab", env.Defaults.Shortcuts["switcher_next"]);
            env.Settings.Enabled = true;
            core.WmSettingsSet(env.Settings);

            var snap = new CoreWindowSnapshot
            {
                Windows = new List<CoreWindowInfo>
                {
                    new()
                    {
                        Id = "w1",
                        Pid = 10,
                        AppName = "Code",
                        Title = "Private Draft Title",
                        Frame = new CoreRect { X = 100, Y = 40, Width = 900, Height = 700 },
                        MonitorId = "m1",
                        Active = true,
                    },
                    new()
                    {
                        Id = "w2",
                        Pid = 20,
                        AppName = "Terminal",
                        Title = "pwsh",
                        Frame = new CoreRect { X = -1500, Y = 40, Width = 800, Height = 600 },
                        MonitorId = "m2",
                    },
                    new()
                    {
                        Id = "self",
                        Pid = 99,
                        AppName = "Keyriven",
                        Title = "Keyriven",
                        IsSelf = true,
                    },
                },
                Monitors = new List<CoreMonitorInfo>
                {
                    new()
                    {
                        Id = "m1",
                        Name = "Primary",
                        Frame = new CoreRect { X = 0, Y = 0, Width = 2560, Height = 1440 },
                        WorkArea = new CoreRect { X = 0, Y = 0, Width = 2560, Height = 1392 },
                        ScaleFactor = 1.5,
                        Primary = true,
                    },
                    new()
                    {
                        Id = "m2",
                        Name = "Left",
                        Frame = new CoreRect { X = -1920, Y = 0, Width = 1920, Height = 1080 },
                        WorkArea = new CoreRect { X = -1920, Y = 0, Width = 1920, Height = 1040 },
                        ScaleFactor = 1.0,
                    },
                },
                ActiveWindowId = "w1",
                SelfPid = 99,
                PhysicalCoordinates = true,
            };
            Assert.Equal(2, core.WmSetSnapshot(snap));

            var search = core.Search(":private", now: 1_760_000_000);
            Assert.Equal("window", search.Mode);
            Assert.Equal("w1", search.Results[0].Value);

            var plan = core.WmPlanAction("w1", "next_monitor");
            Assert.Equal("move_resize", plan.Kind);
            Assert.Equal("m2", plan.TargetMonitorId);

            var (beginView, _) = core.WmSwitcher("begin", reverse: false);
            Assert.Equal("w2", beginView?.SelectedId);
            var (_, releaseDecision) = core.WmSwitcher("release");
            Assert.Equal("activate", releaseDecision?.Status);
            Assert.Equal("w2", releaseDecision?.WindowId);

            var planned = core.WmPlanShortcuts(
                "windows",
                launcherHotkey: "ctrl+space",
                occupied: new[] { new CoreOccupiedShortcut { Chord = "ctrl+alt+tab", Source = "Other app" } });
            Assert.Equal("conflict", planned.First(p => p.Action == "switcher_next").Status);

            var disk = File.ReadAllText(Path.Combine(dir, "window-management.json"));
            Assert.DoesNotContain("Private Draft Title", disk, StringComparison.Ordinal);
        }
        finally
        {
            if (Directory.Exists(dir))
            {
                Directory.Delete(dir, recursive: true);
            }
        }
    }

    [Fact]
    public void SwitcherModifierPolicyHandlesCustomChordsAndFastReleases()
    {
        var ctrlAltShift = SwitcherModifierPolicy.HoldModifiersForChord("ctrl+alt+shift+tab");
        Assert.Equal(new SwitcherHoldModifiers(Ctrl: true, Alt: true, Shift: false), ctrlAltShift);
        // Releasing Shift keeps cycling while Ctrl+Alt remain held.
        Assert.False(SwitcherModifierPolicy.ShouldCommit(ctrlAltShift, ctrlDown: true, altDown: true, shiftDown: false));
        // Releasing either Ctrl or Alt commits.
        Assert.True(SwitcherModifierPolicy.ShouldCommit(ctrlAltShift, ctrlDown: false, altDown: true, shiftDown: false));
        Assert.True(SwitcherModifierPolicy.ShouldCommit(ctrlAltShift, ctrlDown: true, altDown: false, shiftDown: false));
        // Fast release before polling commits immediately.
        Assert.True(SwitcherModifierPolicy.ShouldCommit(ctrlAltShift, ctrlDown: false, altDown: false, shiftDown: false));

        // Ctrl-only custom chord ignores Alt state.
        var ctrlOnly = SwitcherModifierPolicy.HoldModifiersForChord("ctrl+tab");
        Assert.Equal(new SwitcherHoldModifiers(Ctrl: true, Alt: false, Shift: false), ctrlOnly);
        Assert.False(SwitcherModifierPolicy.ShouldCommit(ctrlOnly, ctrlDown: true, altDown: false, shiftDown: false));
        Assert.True(SwitcherModifierPolicy.ShouldCommit(ctrlOnly, ctrlDown: false, altDown: true, shiftDown: false));

        // Shift-only custom binding tracks Shift instead of defaulting to Alt.
        var shiftOnly = SwitcherModifierPolicy.HoldModifiersForChord("shift+f12");
        Assert.Equal(new SwitcherHoldModifiers(Ctrl: false, Alt: false, Shift: true), shiftOnly);
        Assert.False(SwitcherModifierPolicy.ShouldCommit(shiftOnly, ctrlDown: false, altDown: false, shiftDown: true));
        Assert.True(SwitcherModifierPolicy.ShouldCommit(shiftOnly, ctrlDown: false, altDown: true, shiftDown: false));

        // Invalid/empty chord commits immediately instead of hanging.
        var invalid = SwitcherModifierPolicy.HoldModifiersForChord("tab");
        Assert.True(invalid.IsEmpty);
        Assert.True(SwitcherModifierPolicy.ShouldCommit(invalid, ctrlDown: true, altDown: true, shiftDown: true));

        // Escape combinations cover held chord, held chord + Shift, and bare Escape.
        Assert.Equal(
            new[]
            {
                new SwitcherHoldModifiers(Ctrl: true, Alt: true, Shift: false),
                new SwitcherHoldModifiers(Ctrl: true, Alt: true, Shift: true),
                new SwitcherHoldModifiers(Ctrl: false, Alt: false, Shift: false),
            },
            SwitcherModifierPolicy.EscapeModifierCombinations(ctrlAltShift));
        Assert.Equal(
            new[]
            {
                new SwitcherHoldModifiers(Ctrl: false, Alt: false, Shift: true),
                new SwitcherHoldModifiers(Ctrl: false, Alt: false, Shift: false),
            },
            SwitcherModifierPolicy.EscapeModifierCombinations(shiftOnly));
        Assert.Equal(
            new[] { new SwitcherHoldModifiers(Ctrl: false, Alt: false, Shift: false) },
            SwitcherModifierPolicy.EscapeModifierCombinations(invalid));
    }
}
