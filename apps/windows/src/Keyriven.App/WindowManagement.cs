using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Threading;
using Keyriven.Core;

namespace Keyriven.App;

/// <summary>
/// Native Win32 window adapter. Uses standard User32/Dwmapi/Shcore APIs with
/// zero low-level keyboard hooks. Respects work areas, negative monitor
/// origins, mixed DPI scaling, DWM extended frame borders, and self-PID exclusion.
/// Titles stay in transient memory only.
/// </summary>
public sealed class Win32WindowAdapter
{
    private const int SwMinimize = 6;
    private const int SwMaximize = 3;
    private const int SwRestore = 9;
    private const uint WmClose = 0x0010;
    private const int GwlExStyle = -20;
    private const int WsExToolWindow = 0x00000080;
    private const int DwmwaExtendedFrameBounds = 9;
    private const int DwmwaCloaked = 14;
    private const int MdtEffectiveDpi = 0;
    private const uint ProcessQueryLimitedInformation = 0x1000;
    private const uint MonitorInfoPrimary = 1;
    private const uint SwpNoZOrder = 0x0004;
    private const uint SwpNoActivate = 0x0010;

    private delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);
    private delegate bool MonitorEnumProc(IntPtr hMonitor, IntPtr hdcMonitor, ref NativeMethods.RECT lprcMonitor, IntPtr dwData);

    [DllImport("user32.dll")] private static extern bool EnumWindows(EnumWindowsProc lpEnumFunc, IntPtr lParam);
    [DllImport("user32.dll")] private static extern bool IsWindow(IntPtr hWnd);
    [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr hWnd);
    [DllImport("user32.dll")] private static extern bool IsIconic(IntPtr hWnd);
    [DllImport("user32.dll")] private static extern bool IsZoomed(IntPtr hWnd);
    [DllImport("user32.dll")] private static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] private static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] private static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
    [DllImport("user32.dll", SetLastError = true)] private static extern bool PostMessage(IntPtr hWnd, uint msg, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int GetWindowText(IntPtr hWnd, StringBuilder lpString, int nMaxCount);
    [DllImport("user32.dll")] private static extern int GetWindowTextLength(IntPtr hWnd);
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);
    [DllImport("user32.dll")] private static extern int GetWindowLong(IntPtr hWnd, int nIndex);
    [DllImport("user32.dll")] private static extern bool EnumDisplayMonitors(IntPtr hdc, IntPtr lprcClip, MonitorEnumProc lpfnEnum, IntPtr dwData);
    [DllImport("dwmapi.dll")] private static extern int DwmGetWindowAttribute(IntPtr hwnd, int dwAttribute, out NativeMethods.RECT pvAttribute, int cbAttribute);
    [DllImport("dwmapi.dll")] private static extern int DwmGetWindowAttribute(IntPtr hwnd, int dwAttribute, out int pvAttribute, int cbAttribute);
    [DllImport("shcore.dll")] private static extern int GetDpiForMonitor(IntPtr hMonitor, int dpiType, out uint dpiX, out uint dpiY);
    [DllImport("kernel32.dll", SetLastError = true)] private static extern IntPtr OpenProcess(uint dwDesiredAccess, bool bInheritHandle, uint dwProcessId);
    [DllImport("kernel32.dll", SetLastError = true)] private static extern bool CloseHandle(IntPtr hObject);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] private static extern bool QueryFullProcessImageName(IntPtr hProcess, int dwFlags, StringBuilder exeName, ref int lpdwSize);

    public List<CoreMonitorInfo> Monitors()
    {
        var list = new List<CoreMonitorInfo>();
        var idx = 0;
        EnumDisplayMonitors(IntPtr.Zero, IntPtr.Zero, (IntPtr hMon, IntPtr _, ref NativeMethods.RECT _, IntPtr _) =>
        {
            var info = new NativeMethods.MONITORINFO { cbSize = Marshal.SizeOf<NativeMethods.MONITORINFO>() };
            if (NativeMethods.GetMonitorInfo(hMon, ref info))
            {
                var scale = 1.0;
                try
                {
                    if (GetDpiForMonitor(hMon, MdtEffectiveDpi, out var dpiX, out _) == 0 && dpiX > 0)
                    {
                        scale = dpiX / 96.0;
                    }
                }
                catch (DllNotFoundException) { }
                catch (EntryPointNotFoundException) { }

                list.Add(new CoreMonitorInfo
                {
                    Id = $"mon:{hMon.ToInt64():X}",
                    Name = $"Display {++idx}",
                    Frame = ToRect(info.rcMonitor),
                    WorkArea = ToRect(info.rcWork),
                    ScaleFactor = scale,
                    Primary = (info.dwFlags & MonitorInfoPrimary) != 0,
                });
            }
            return true;
        }, IntPtr.Zero);
        return list;
    }

    public CoreWindowSnapshot Snapshot()
    {
        var selfPid = (uint)Environment.ProcessId;
        var monitors = Monitors();
        var foreground = GetForegroundWindow();
        var windows = new List<CoreWindowInfo>();
        string? activeId = null;

        EnumWindows((hwnd, _) =>
        {
            if (!IsWindowVisible(hwnd))
            {
                return true;
            }
            var exStyle = GetWindowLong(hwnd, GwlExStyle);
            if ((exStyle & WsExToolWindow) != 0)
            {
                return true;
            }
            if (DwmGetWindowAttribute(hwnd, DwmwaCloaked, out int cloaked, sizeof(int)) == 0 && cloaked != 0)
            {
                return true;
            }
            var titleLen = GetWindowTextLength(hwnd);
            if (titleLen <= 0)
            {
                return true;
            }
            GetWindowThreadProcessId(hwnd, out var pid);
            if (pid == selfPid)
            {
                return true;
            }
            var sb = new StringBuilder(titleLen + 1);
            _ = GetWindowText(hwnd, sb, sb.Capacity);
            var title = sb.ToString().Trim();
            if (title.Length == 0)
            {
                return true;
            }

            var frame = GetVisibleFrame(hwnd);
            var id = $"0x{hwnd.ToInt64():X}";
            var isActive = hwnd == foreground;
            if (isActive)
            {
                activeId = id;
            }
            var monitorId = FindMonitorId(frame, monitors);

            windows.Add(new CoreWindowInfo
            {
                Id = id,
                Pid = pid,
                AppName = ProcessNameForPid(pid),
                Title = title,
                Frame = frame,
                MonitorId = monitorId,
                Minimized = IsIconic(hwnd),
                Maximized = IsZoomed(hwnd),
                Active = isActive,
                Normal = true,
                Resizable = true,
                Closable = true,
                Minimizable = true,
                IsSelf = false,
            });
            return true;
        }, IntPtr.Zero);

        return new CoreWindowSnapshot
        {
            Windows = windows,
            Monitors = monitors,
            ActiveWindowId = activeId,
            SelfPid = selfPid,
            PhysicalCoordinates = true,
        };
    }

    public string? Apply(CoreWindowCommandPlan plan)
    {
        if (!TryParseHwnd(plan.WindowId, out var hwnd) || !IsWindow(hwnd))
        {
            return "That window is no longer open.";
        }
        GetWindowThreadProcessId(hwnd, out var pid);
        if (pid == (uint)Environment.ProcessId)
        {
            return "Keyriven will not target its own windows.";
        }

        switch (plan.Kind)
        {
            case "focus":
                if (IsIconic(hwnd))
                {
                    _ = ShowWindow(hwnd, SwRestore);
                }
                return SetForegroundWindow(hwnd)
                    ? null
                    : "Windows prevented foreground focus (the target window may be elevated/UIPI-protected).";
            case "minimize":
                return ShowWindow(hwnd, SwMinimize)
                    ? null
                    : "Windows could not minimize this window.";
            case "close":
                return PostMessage(hwnd, WmClose, IntPtr.Zero, IntPtr.Zero)
                    ? null
                    : "Windows refused to close this window (it may be elevated/UIPI-protected).";
            case "maximize":
                if (plan.Unminimize == true && IsIconic(hwnd))
                {
                    _ = ShowWindow(hwnd, SwRestore);
                }
                return ShowWindow(hwnd, SwMaximize)
                    ? null
                    : "Windows could not maximize this window.";
            case "move_resize":
            case "restore":
                if (plan.TargetFrame is null)
                {
                    return "No target frame was computed.";
                }
                if ((plan.Unminimize == true && IsIconic(hwnd)) || (plan.Unmaximize == true && IsZoomed(hwnd)))
                {
                    _ = ShowWindow(hwnd, SwRestore);
                }
                var adjusted = CompensateForExtendedFrame(hwnd, plan.TargetFrame);
                if (!NativeMethods.SetWindowPos(
                        hwnd,
                        IntPtr.Zero,
                        adjusted.X,
                        adjusted.Y,
                        adjusted.Width,
                        adjusted.Height,
                        SwpNoZOrder | SwpNoActivate))
                {
                    return "Windows refused to move or resize this window (it may be elevated/UIPI-protected).";
                }
                return null;
            default:
                return "Unsupported window command.";
        }
    }

    private static CoreRect GetVisibleFrame(IntPtr hwnd)
    {
        if (DwmGetWindowAttribute(hwnd, DwmwaExtendedFrameBounds, out NativeMethods.RECT dwm, Marshal.SizeOf<NativeMethods.RECT>()) == 0)
        {
            return ToRect(dwm);
        }
        if (NativeMethods.GetWindowRect(hwnd, out var rect))
        {
            return ToRect(rect);
        }
        return new CoreRect();
    }

    private static CoreRect CompensateForExtendedFrame(IntPtr hwnd, CoreRect desiredVisible)
    {
        if (!NativeMethods.GetWindowRect(hwnd, out var winRect)
            || DwmGetWindowAttribute(hwnd, DwmwaExtendedFrameBounds, out NativeMethods.RECT extRect, Marshal.SizeOf<NativeMethods.RECT>()) != 0)
        {
            return desiredVisible;
        }
        var padLeft = extRect.Left - winRect.Left;
        var padTop = extRect.Top - winRect.Top;
        var padRight = winRect.Right - extRect.Right;
        var padBottom = winRect.Bottom - extRect.Bottom;
        return new CoreRect
        {
            X = desiredVisible.X - padLeft,
            Y = desiredVisible.Y - padTop,
            Width = Math.Max(1, desiredVisible.Width + padLeft + padRight),
            Height = Math.Max(1, desiredVisible.Height + padTop + padBottom),
        };
    }

    private static string FindMonitorId(CoreRect frame, IReadOnlyList<CoreMonitorInfo> monitors)
    {
        var cx = frame.X + frame.Width / 2;
        var cy = frame.Y + frame.Height / 2;
        foreach (var mon in monitors)
        {
            if (cx >= mon.Frame.X && cx < mon.Frame.X + mon.Frame.Width
                && cy >= mon.Frame.Y && cy < mon.Frame.Y + mon.Frame.Height)
            {
                return mon.Id;
            }
        }
        return monitors.FirstOrDefault()?.Id ?? string.Empty;
    }

    private static string ProcessNameForPid(uint pid)
    {
        var handle = OpenProcess(ProcessQueryLimitedInformation, false, pid);
        if (handle != IntPtr.Zero)
        {
            try
            {
                var buffer = new StringBuilder(1024);
                var len = buffer.Capacity;
                if (QueryFullProcessImageName(handle, 0, buffer, ref len))
                {
                    return Path.GetFileNameWithoutExtension(buffer.ToString());
                }
            }
            finally
            {
                CloseHandle(handle);
            }
        }
        try
        {
            return Process.GetProcessById((int)pid).ProcessName;
        }
        catch (Exception)
        {
            return string.Empty;
        }
    }

    private static CoreRect ToRect(NativeMethods.RECT r) => new()
    {
        X = r.Left,
        Y = r.Top,
        Width = Math.Max(0, r.Right - r.Left),
        Height = Math.Max(0, r.Bottom - r.Top),
    };

    private static bool TryParseHwnd(string id, out IntPtr hwnd)
    {
        hwnd = IntPtr.Zero;
        var trimmed = id.Trim();
        if (trimmed.StartsWith("0x", StringComparison.OrdinalIgnoreCase))
        {
            if (long.TryParse(trimmed[2..], System.Globalization.NumberStyles.HexNumber, null, out var val))
            {
                hwnd = new IntPtr(val);
                return hwnd != IntPtr.Zero;
            }
            return false;
        }
        if (long.TryParse(trimmed, out var dec))
        {
            hwnd = new IntPtr(dec);
            return hwnd != IntPtr.Zero;
        }
        return false;
    }
}

/// <summary>Floating HUD shown only while cycling the MRU window switcher.</summary>
public sealed class WindowSwitcherWindow : Window
{
    private readonly StackPanel _itemsPanel = new() { Margin = new Thickness(12) };

    public WindowSwitcherWindow()
    {
        WindowStyle = WindowStyle.None;
        AllowsTransparency = true;
        Background = Brushes.Transparent;
        Topmost = true;
        ShowInTaskbar = false;
        Width = 520;
        SizeToContent = SizeToContent.Height;
        WindowStartupLocation = WindowStartupLocation.CenterScreen;
        Title = "Keyriven Window Switcher";

        var border = new Border
        {
            CornerRadius = new CornerRadius(14),
            BorderThickness = new Thickness(1),
            Child = new StackPanel
            {
                Children =
                {
                    _itemsPanel,
                    new TextBlock
                    {
                        Text = "Release modifier to activate · Shift reverses · Esc cancels",
                        FontSize = 11,
                        Margin = new Thickness(12, 0, 12, 10),
                        HorizontalAlignment = HorizontalAlignment.Center,
                        Opacity = 0.72,
                    },
                },
            },
        };
        border.SetResourceReference(Border.BackgroundProperty, "PaletteBackgroundBrush");
        border.SetResourceReference(Border.BorderBrushProperty, "PaletteBorderBrush");
        Content = border;
    }

    public void UpdateView(CoreSwitcherView view)
    {
        _itemsPanel.Children.Clear();
        var maxVisible = Math.Min(view.Items.Count, 8);
        var start = Math.Max(0, Math.Min(view.SelectedIndex - maxVisible / 2, Math.Max(0, view.Items.Count - maxVisible)));
        var end = Math.Min(view.Items.Count, start + maxVisible);
        for (var i = start; i < end; i++)
        {
            var item = view.Items[i];
            var selected = i == view.SelectedIndex;
            var row = new Border
            {
                CornerRadius = new CornerRadius(8),
                Padding = new Thickness(12, 6, 12, 6),
                Margin = new Thickness(0, 2, 0, 2),
                Child = new StackPanel
                {
                    Children =
                    {
                        new TextBlock
                        {
                            Text = string.IsNullOrWhiteSpace(item.Title) ? item.AppName : item.Title,
                            FontSize = 13.5,
                            FontWeight = selected ? FontWeights.SemiBold : FontWeights.Medium,
                            TextTrimming = TextTrimming.CharacterEllipsis,
                        },
                        new TextBlock
                        {
                            Text = item.Minimized ? $"{item.AppName} · minimized" : item.AppName,
                            FontSize = 11.5,
                            Opacity = 0.7,
                            TextTrimming = TextTrimming.CharacterEllipsis,
                        },
                    },
                },
            };
            if (selected)
            {
                row.SetResourceReference(Border.BackgroundProperty, "SelectionBackgroundBrush");
            }
            _itemsPanel.Children.Add(row);
        }
    }
}

/// <summary>
/// Opt-in Win32 window-management coordinator using RegisterHotKey (no global
/// keyboard hook) and a passive modifier-release timer only while the MRU HUD
/// is visible.
/// </summary>
public sealed class WindowManagementCoordinator : IDisposable
{
    private const int HotkeyBaseId = 0x5700;
    private const int EscapeHotkeyBaseId = 0x57FD;
    private const int VkMenu = 0x12;
    private const int VkControl = 0x11;
    private const int VkShift = 0x10;
    private const int VkEscape = 0x1B;

    [DllImport("user32.dll")] private static extern short GetAsyncKeyState(int vKey);

    private readonly KeyrivenCoreBridge _core;
    private readonly Win32WindowAdapter _adapter = new();
    private readonly Dictionary<int, (string Action, string Binding)> _hotkeyActions = new();
    private IntPtr _hwnd;
    private HwndSource? _source;
    private WindowSwitcherWindow? _hud;
    private DispatcherTimer? _releaseTimer;
    private bool _switcherActive;
    private readonly List<int> _escapeHotkeyIds = new();
    private long _switcherGeneration;
    private SwitcherHoldModifiers _switcherHold;
    private string? _launcherHotkeyToken;

    public List<CorePlannedShortcut> LastPlan { get; private set; } = new();
    public CoreCapabilityReport? LastCapabilities { get; private set; }

    public WindowManagementCoordinator(KeyrivenCoreBridge core)
    {
        _core = core;
    }

    public void Attach(IntPtr hwnd, string? launcherHotkeyToken)
    {
        _hwnd = hwnd;
        _launcherHotkeyToken = launcherHotkeyToken;
        _source = HwndSource.FromHwnd(hwnd);
        _source?.AddHook(WndProc);
        LastCapabilities = _core.WmSetCapabilities("windows");
        ApplyRegistrations();
    }

    public CoreWindowSettingsEnvelope SettingsAndDefaults() => _core.WmSettingsGet("windows");

    public CoreWindowSnapshot RefreshSnapshot()
    {
        LastCapabilities = _core.WmSetCapabilities("windows");
        var snap = _adapter.Snapshot();
        _core.WmSetSnapshot(snap);
        return snap;
    }

    public List<CorePlannedShortcut> SaveSettings(CoreWindowSettings settings)
    {
        _core.WmSettingsSet(settings);
        ApplyRegistrations();
        return LastPlan;
    }

    public string? PerformAction(string? windowId, string action)
    {
        RefreshSnapshot();
        try
        {
            var plan = _core.WmPlanAction(windowId, action);
            return _adapter.Apply(plan);
        }
        catch (Exception ex)
        {
            return ex.Message;
        }
    }

    public void ApplyRegistrations()
    {
        UnregisterAll();
        var data = _core.WmSettingsGet("windows");
        var plan = _core.WmPlanShortcuts("windows", _launcherHotkeyToken, Array.Empty<CoreOccupiedShortcut>());
        if (data.Settings.Enabled && _hwnd != IntPtr.Zero)
        {
            var nextId = HotkeyBaseId;
            foreach (var item in plan)
            {
                if (item.Status != "ready" || !TryParseChord(item.Binding, out var mods, out var vk))
                {
                    continue;
                }
                if (NativeMethods.RegisterHotKey(_hwnd, nextId, mods | NativeMethods.ModNoRepeat, vk))
                {
                    _hotkeyActions[nextId] = (item.Action, item.Binding);
                    nextId++;
                }
                else
                {
                    item.Status = "conflict";
                    item.ConflictReason = "Already registered by another application.";
                }
            }
        }
        LastPlan = plan;
    }

    private void UnregisterAll()
    {
        if (_hwnd != IntPtr.Zero)
        {
            foreach (var id in _hotkeyActions.Keys)
            {
                NativeMethods.UnregisterHotKey(_hwnd, id);
            }
        }
        _hotkeyActions.Clear();
    }

    private IntPtr WndProc(IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam, ref bool handled)
    {
        if (msg == NativeMethods.WmHotkey)
        {
            var id = wParam.ToInt32();
            if (_escapeHotkeyIds.Contains(id) && _switcherActive)
            {
                handled = true;
                CancelSwitcher();
                return IntPtr.Zero;
            }
            if (_hotkeyActions.TryGetValue(id, out var entry))
            {
                handled = true;
                if (entry.Action is "switcher_next" or "switcher_prev")
                {
                    AdvanceSwitcher(entry.Action == "switcher_prev", entry.Binding);
                }
                else
                {
                    var error = PerformAction(null, entry.Action);
                    if (!string.IsNullOrEmpty(error))
                    {
                        MessageBox.Show(error, "Window Management", MessageBoxButton.OK, MessageBoxImage.Warning);
                    }
                }
            }
        }
        return IntPtr.Zero;
    }

    private static (bool Ctrl, bool Alt, bool Shift) ReadModifierState() => (
        (GetAsyncKeyState(VkControl) & 0x8000) != 0,
        (GetAsyncKeyState(VkMenu) & 0x8000) != 0,
        (GetAsyncKeyState(VkShift) & 0x8000) != 0);

    private void AdvanceSwitcher(bool reverse, string binding)
    {
        RefreshSnapshot();
        var op = _switcherActive ? "step" : "begin";
        var (view, _) = _core.WmSwitcher(op, reverse);
        if (view is null || !view.Active)
        {
            CancelSwitcher();
            return;
        }
        if (!_switcherActive)
        {
            var hold = SwitcherModifierPolicy.HoldModifiersForChord(binding);
            var (ctrlDown, altDown, shiftDown) = ReadModifierState();
            if (SwitcherModifierPolicy.ShouldCommit(hold, ctrlDown, altDown, shiftDown))
            {
                // Fast tap-and-release before AdvanceSwitcher ran: activate immediately
                // instead of opening a stuck HUD.
                CommitSwitcherRelease();
                return;
            }
            _switcherActive = true;
            _switcherGeneration++;
            _switcherHold = hold;
            RegisterEscapeHotkeys(hold);
            _hud ??= new WindowSwitcherWindow();
            StartReleaseTimer(_switcherGeneration);
        }
        _hud?.UpdateView(view);
        if (_hud is not null && !_hud.IsVisible)
        {
            _hud.Show();
        }
    }

    private void StartReleaseTimer(long generation)
    {
        _releaseTimer?.Stop();
        _releaseTimer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(25) };
        _releaseTimer.Tick += (_, _) =>
        {
            if (!_switcherActive || generation != _switcherGeneration)
            {
                _releaseTimer?.Stop();
                return;
            }
            if ((GetAsyncKeyState(VkEscape) & 0x8000) != 0)
            {
                CancelSwitcher();
                return;
            }
            var (ctrlDown, altDown, shiftDown) = ReadModifierState();
            if (SwitcherModifierPolicy.ShouldCommit(_switcherHold, ctrlDown, altDown, shiftDown))
            {
                CommitSwitcherRelease();
            }
        };
        _releaseTimer.Start();
    }

    private void CommitSwitcherRelease()
    {
        StopSwitcherUi();
        RefreshSnapshot();
        var (_, decision) = _core.WmSwitcher("release");
        if (decision?.Status == "activate" && !string.IsNullOrEmpty(decision.WindowId))
        {
            var err = _adapter.Apply(new CoreWindowCommandPlan { Kind = "focus", WindowId = decision.WindowId });
            if (!string.IsNullOrEmpty(err))
            {
                MessageBox.Show(err, "Window Management", MessageBoxButton.OK, MessageBoxImage.Warning);
            }
        }
    }

    public void CancelSwitcher()
    {
        StopSwitcherUi();
        _ = _core.WmSwitcher("cancel");
    }

    private void RegisterEscapeHotkeys(SwitcherHoldModifiers hold)
    {
        UnregisterEscapeHotkeys();
        if (_hwnd == IntPtr.Zero)
        {
            return;
        }
        var combos = SwitcherModifierPolicy.EscapeModifierCombinations(hold);
        for (var i = 0; i < combos.Length; i++)
        {
            var combo = combos[i];
            uint mods = NativeMethods.ModNoRepeat;
            if (combo.Ctrl) mods |= NativeMethods.ModControl;
            if (combo.Alt) mods |= NativeMethods.ModAlt;
            if (combo.Shift) mods |= NativeMethods.ModShift;
            var id = EscapeHotkeyBaseId + i;
            if (NativeMethods.RegisterHotKey(_hwnd, id, mods, VkEscape))
            {
                _escapeHotkeyIds.Add(id);
            }
        }
    }

    private void UnregisterEscapeHotkeys()
    {
        if (_hwnd != IntPtr.Zero)
        {
            foreach (var id in _escapeHotkeyIds)
            {
                NativeMethods.UnregisterHotKey(_hwnd, id);
            }
        }
        _escapeHotkeyIds.Clear();
    }

    private void StopSwitcherUi()
    {
        _switcherActive = false;
        _switcherGeneration++;
        _switcherHold = default;
        UnregisterEscapeHotkeys();
        _releaseTimer?.Stop();
        _releaseTimer = null;
        _hud?.Hide();
    }

    private static bool TryParseChord(string canonical, out uint mods, out uint vk)
    {
        mods = 0;
        vk = 0;
        var parts = canonical.ToLowerInvariant().Split('+', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
        if (parts.Length < 2)
        {
            return false;
        }
        for (var i = 0; i < parts.Length - 1; i++)
        {
            switch (parts[i])
            {
                case "ctrl": case "control": mods |= NativeMethods.ModControl; break;
                case "alt": case "option": mods |= NativeMethods.ModAlt; break;
                case "shift": mods |= NativeMethods.ModShift; break;
                case "win": case "meta": case "super": return false;
                default: return false;
            }
        }
        vk = parts[^1] switch
        {
            "left" => 0x25,
            "up" => 0x26,
            "right" => 0x27,
            "down" => 0x28,
            "tab" => 0x09,
            "space" => 0x20,
            "return" => 0x0D,
            "home" => 0x24,
            "end" => 0x23,
            "pageup" => 0x21,
            "pagedown" => 0x22,
            var k when k.Length == 1 && char.IsAsciiLetterOrDigit(k[0]) => char.ToUpperInvariant(k[0]),
            var f when f.StartsWith('f') && int.TryParse(f[1..], out var num) && num is >= 1 and <= 12 => (uint)(0x70 + num - 1),
            _ => 0,
        };
        return mods != 0 && vk != 0;
    }

    public void Dispose()
    {
        StopSwitcherUi();
        UnregisterAll();
        _source?.RemoveHook(WndProc);
        _source = null;
        _hud?.Close();
        _hud = null;
    }
}

/// <summary>Opt-in window-management settings dialog for Windows.</summary>
public sealed class WindowManagementSettingsWindow : Window
{
    private readonly WindowManagementCoordinator _coordinator;
    private readonly CheckBox _enabledBox = new() { Content = "Enable optional window management and global shortcuts" };
    private readonly CheckBox _minimizedBox = new() { Content = "Include minimized windows in MRU switcher", Margin = new Thickness(0, 6, 0, 0) };
    private readonly TextBlock _summaryText = new() { TextWrapping = TextWrapping.Wrap, Margin = new Thickness(0, 10, 0, 8), Opacity = 0.8 };
    private readonly StackPanel _rowsPanel = new();
    private readonly TextBlock _statusText = new() { TextWrapping = TextWrapping.Wrap, Margin = new Thickness(0, 8, 0, 0) };
    private readonly Dictionary<string, TextBox> _fields = new();
    private Dictionary<string, string> _defaults = new();

    public WindowManagementSettingsWindow(WindowManagementCoordinator coordinator)
    {
        _coordinator = coordinator;
        Title = "Window Management Settings";
        Width = 600;
        Height = 680;
        WindowStartupLocation = WindowStartupLocation.CenterScreen;
        FontFamily = new FontFamily("Segoe UI");

        var root = new DockPanel { Margin = new Thickness(20) };
        var header = new StackPanel();
        header.Children.Add(new TextBlock { Text = "Window Management (optional)", FontSize = 18, FontWeight = FontWeights.SemiBold });
        header.Children.Add(_enabledBox);
        header.Children.Add(_minimizedBox);
        header.Children.Add(_summaryText);
        header.Children.Add(new TextBlock
        {
            Text = "Per-action shortcuts (e.g. ctrl+alt+left, ctrl+alt+tab; blank to unbind). Win+*, Alt+Tab and existing shortcuts are never stolen.",
            TextWrapping = TextWrapping.Wrap,
            FontSize = 11.5,
            Opacity = 0.72,
            Margin = new Thickness(0, 0, 0, 8),
        });
        DockPanel.SetDock(header, Dock.Top);
        root.Children.Add(header);

        var footer = new StackPanel();
        footer.Children.Add(_statusText);
        var buttons = new StackPanel { Orientation = Orientation.Horizontal, HorizontalAlignment = HorizontalAlignment.Right, Margin = new Thickness(0, 12, 0, 0) };
        var reset = new Button { Content = "Reset Defaults", Padding = new Thickness(12, 6, 12, 6), Margin = new Thickness(0, 0, 8, 0) };
        reset.Click += (_, _) =>
        {
            foreach (var (action, box) in _fields)
            {
                box.Text = _defaults.TryGetValue(action, out var def) ? def : string.Empty;
            }
            _statusText.Text = "Loaded defaults. Click Save & Apply to persist.";
        };
        var save = new Button { Content = "Save & Apply", Padding = new Thickness(14, 6, 14, 6), IsDefault = true };
        save.Click += (_, _) => Save();
        buttons.Children.Add(reset);
        buttons.Children.Add(save);
        footer.Children.Add(buttons);
        DockPanel.SetDock(footer, Dock.Bottom);
        root.Children.Add(footer);

        root.Children.Add(new ScrollViewer { Content = _rowsPanel, VerticalScrollBarVisibility = ScrollBarVisibility.Auto });
        Content = root;
        Reload();
    }

    private void Reload()
    {
        var data = _coordinator.SettingsAndDefaults();
        _defaults = data.Defaults.Shortcuts;
        _enabledBox.IsChecked = data.Settings.Enabled;
        _minimizedBox.IsChecked = data.Settings.IncludeMinimizedInSwitcher;
        _summaryText.Text = _coordinator.LastCapabilities is { } caps
            ? $"{caps.Summary} {caps.SetupGuidance}"
            : "Win32 window management status unavailable.";
        _coordinator.ApplyRegistrations();
        _rowsPanel.Children.Clear();
        _fields.Clear();

        foreach (var item in _coordinator.LastPlan)
        {
            var grid = new Grid { Margin = new Thickness(0, 4, 0, 4) };
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(210) });
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            grid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
            grid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });

            var label = new TextBlock { Text = item.Label, VerticalAlignment = VerticalAlignment.Center, FontWeight = FontWeights.Medium };
            Grid.SetRow(label, 0);
            Grid.SetColumn(label, 0);

            var box = new TextBox
            {
                Text = data.Settings.Shortcuts.TryGetValue(item.Action, out var raw) ? raw : string.Empty,
                Height = 26,
                VerticalContentAlignment = VerticalAlignment.Center,
            };
            AutomationProperties.SetName(box, item.Label + " shortcut");
            Grid.SetRow(box, 0);
            Grid.SetColumn(box, 1);

            var status = new TextBlock
            {
                Text = item.ConflictReason is not null
                    ? $"Conflict: {item.ConflictReason}"
                    : item.Status == "ready" ? $"Active ({item.Display})" : item.Status,
                FontSize = 11,
                Margin = new Thickness(0, 2, 0, 0),
                Foreground = item.Status == "conflict" ? Brushes.Firebrick : SystemColors.GrayTextBrush,
            };
            Grid.SetRow(status, 1);
            Grid.SetColumn(status, 1);

            grid.Children.Add(label);
            grid.Children.Add(box);
            grid.Children.Add(status);
            _rowsPanel.Children.Add(grid);
            _fields[item.Action] = box;
        }
    }

    private void Save()
    {
        var map = _fields.ToDictionary(kv => kv.Key, kv => kv.Value.Text.Trim());
        var settings = new CoreWindowSettings
        {
            Enabled = _enabledBox.IsChecked == true,
            Shortcuts = map,
            IncludeMinimizedInSwitcher = _minimizedBox.IsChecked == true,
        };
        try
        {
            var plan = _coordinator.SaveSettings(settings);
            var conflicts = plan.Count(p => p.Status == "conflict");
            _statusText.Text = conflicts > 0
                ? $"Saved. {conflicts} shortcut(s) skipped due to conflict — existing shortcuts preserved."
                : settings.Enabled
                    ? "Saved and applied opt-in window management shortcuts."
                    : "Saved. Window management is off.";
            Reload();
        }
        catch (Exception ex)
        {
            _statusText.Text = ex.Message;
        }
    }
}
