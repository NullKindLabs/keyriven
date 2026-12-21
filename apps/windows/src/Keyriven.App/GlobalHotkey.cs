using System.Windows.Interop;

namespace Keyriven.App;

public sealed record HotkeyBinding(
    string Token,
    string DisplayName,
    uint Modifiers,
    uint VirtualKey,
    bool Reserved = false);

/// <summary>
/// Global hotkey policy. Win+Space is reserved for Windows' input-language
/// switcher and is never registered or hooked; free fallbacks are attempted in
/// order with RegisterHotKey, which reports collisions instead of stealing.
/// </summary>
public static class HotkeyPlanner
{
    private const uint VkSpace = 0x20;

    public static IReadOnlyList<HotkeyBinding> Defaults { get; } = new[]
    {
        // Win+Space (input language) and Alt+Space (window system menu) are OS
        // chords and are never registered by default.
        new HotkeyBinding("win+space", "Win+Space", NativeMethods.ModWin, VkSpace, Reserved: true),
        new HotkeyBinding("ctrl+space", "Ctrl+Space", NativeMethods.ModControl, VkSpace),
        new HotkeyBinding(
            "ctrl+shift+space",
            "Ctrl+Shift+Space",
            NativeMethods.ModControl | NativeMethods.ModShift,
            VkSpace),
        new HotkeyBinding(
            "ctrl+alt+space",
            "Ctrl+Alt+Space",
            NativeMethods.ModControl | NativeMethods.ModAlt,
            VkSpace),
        new HotkeyBinding(
            "ctrl+alt+shift+space",
            "Ctrl+Alt+Shift+Space",
            NativeMethods.ModControl | NativeMethods.ModAlt | NativeMethods.ModShift,
            VkSpace),
    };

    public static HotkeyBinding? Parse(string? spec)
    {
        if (string.IsNullOrWhiteSpace(spec))
        {
            return null;
        }
        var parts = spec.ToLowerInvariant()
            .Split('+', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
        if (parts.Length == 0)
        {
            return null;
        }
        uint modifiers = 0;
        var sawSpace = false;
        foreach (var part in parts)
        {
            switch (part)
            {
                case "ctrl":
                case "control":
                    modifiers |= NativeMethods.ModControl;
                    break;
                case "alt":
                case "option":
                    modifiers |= NativeMethods.ModAlt;
                    break;
                case "shift":
                    modifiers |= NativeMethods.ModShift;
                    break;
                case "win":
                case "cmd":
                case "super":
                    modifiers |= NativeMethods.ModWin;
                    break;
                case "space":
                    sawSpace = true;
                    break;
                default:
                    return null;
            }
        }
        if (!sawSpace || modifiers == 0)
        {
            return null;
        }
        var token = spec.ToLowerInvariant().Replace(" ", string.Empty, StringComparison.Ordinal);
        return new HotkeyBinding(
            token,
            DisplayName(modifiers),
            modifiers,
            VkSpace,
            Reserved: (modifiers & NativeMethods.ModWin) != 0);
    }

    public static IReadOnlyList<HotkeyBinding> Candidates(string? overrideSpec)
    {
        var list = Defaults.ToList();
        var parsed = Parse(overrideSpec);
        if (parsed is not null)
        {
            list.RemoveAll(existing => existing.Modifiers == parsed.Modifiers && existing.VirtualKey == parsed.VirtualKey);
            list.Insert(0, parsed);
        }
        return list;
    }

    private static string DisplayName(uint modifiers)
    {
        var prefix = string.Empty;
        if ((modifiers & NativeMethods.ModControl) != 0) prefix += "Ctrl+";
        if ((modifiers & NativeMethods.ModAlt) != 0) prefix += "Alt+";
        if ((modifiers & NativeMethods.ModShift) != 0) prefix += "Shift+";
        if ((modifiers & NativeMethods.ModWin) != 0) prefix += "Win+";
        return prefix + "Space";
    }
}

/// <summary>Registers one WM_HOTKEY chord on the WPF window's HWND.</summary>
public sealed class GlobalHotkey : IDisposable
{
    private const int HotkeyId = 0x5254;
    private IntPtr _windowHandle;
    private HwndSource? _source;
    private Action? _onPressed;
    private bool _registered;

    public HotkeyBinding? Active { get; private set; }

    public void Attach(IntPtr windowHandle, Action onPressed)
    {
        _windowHandle = windowHandle;
        _onPressed = onPressed;
        _source = HwndSource.FromHwnd(windowHandle);
        _source?.AddHook(WindowProc);

        var overrideSpec = Environment.GetEnvironmentVariable("KEYRIVEN_HOTKEY");
        foreach (var candidate in HotkeyPlanner.Candidates(overrideSpec))
        {
            if (candidate.Reserved)
            {
                // Never hook or steal Win+Space (language switcher) or any Win chord.
                continue;
            }
            if (NativeMethods.RegisterHotKey(
                    windowHandle,
                    HotkeyId,
                    candidate.Modifiers | NativeMethods.ModNoRepeat,
                    candidate.VirtualKey))
            {
                Active = candidate;
                _registered = true;
                break;
            }
        }
    }

    public void Dispose()
    {
        if (_registered && _windowHandle != IntPtr.Zero)
        {
            NativeMethods.UnregisterHotKey(_windowHandle, HotkeyId);
        }
        _registered = false;
        _source?.RemoveHook(WindowProc);
        _source = null;
        _onPressed = null;
        Active = null;
    }

    private IntPtr WindowProc(IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam, ref bool handled)
    {
        if (msg == NativeMethods.WmHotkey && wParam.ToInt32() == HotkeyId)
        {
            _onPressed?.Invoke();
        }
        return IntPtr.Zero;
    }
}
