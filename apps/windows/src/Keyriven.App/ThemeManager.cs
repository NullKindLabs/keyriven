using System.Windows;
using System.Windows.Media;
using Microsoft.Win32;

namespace Keyriven.App;

/// <summary>Applies light/dark (or Windows high contrast) brushes at runtime.</summary>
public static class ThemeManager
{
    public static bool IsDarkMode()
    {
        try
        {
            using var key = Registry.CurrentUser.OpenSubKey(
                @"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
            if (key?.GetValue("AppsUseLightTheme") is int value)
            {
                return value == 0;
            }
        }
        catch (Exception)
        {
        }
        return false;
    }

    public static void Apply(ResourceDictionary resources)
    {
        if (SystemParameters.HighContrast)
        {
            ApplyHighContrast(resources);
            return;
        }

        var dark = IsDarkMode();
        if (dark)
        {
            Set(resources, "PaletteBackgroundBrush", 0xFF, 0x1D, 0x1C, 0x22);
            Set(resources, "PaletteBorderBrush", 0x24, 0xFF, 0xFF, 0xFF);
            Set(resources, "PrimaryTextBrush", 0xFF, 0xF4, 0xF2, 0xFA);
            Set(resources, "SecondaryTextBrush", 0xFF, 0xA8, 0xA4, 0xB6);
            Set(resources, "PlaceholderTextBrush", 0xFF, 0x80, 0x7C, 0x90);
            Set(resources, "AccentBrush", 0xFF, 0xA9, 0x9B, 0xF8);
            Set(resources, "AccentTextBrush", 0xFF, 0xCA, 0xC0, 0xFF);
            Set(resources, "SelectionBackgroundBrush", 0x33, 0xA9, 0x9B, 0xF8);
            Set(resources, "SelectionSolidBrush", 0x66, 0xA9, 0x9B, 0xF8);
            Set(resources, "DividerBrush", 0x1F, 0xFF, 0xFF, 0xFF);
            Set(resources, "GlyphBackgroundBrush", 0x26, 0xA9, 0x9B, 0xF8);
            Set(resources, "BadgeBackgroundBrush", 0x24, 0xA9, 0x9B, 0xF8);
            Set(resources, "BadgeBorderBrush", 0x4D, 0xA9, 0x9B, 0xF8);
        }
        else
        {
            Set(resources, "PaletteBackgroundBrush", 0xFF, 0xF8, 0xF7, 0xFC);
            Set(resources, "PaletteBorderBrush", 0x1A, 0x14, 0x12, 0x1E);
            Set(resources, "PrimaryTextBrush", 0xFF, 0x1B, 0x1A, 0x21);
            Set(resources, "SecondaryTextBrush", 0xFF, 0x68, 0x64, 0x74);
            Set(resources, "PlaceholderTextBrush", 0xFF, 0x8E, 0x8A, 0x9A);
            Set(resources, "AccentBrush", 0xFF, 0x74, 0x62, 0xE0);
            Set(resources, "AccentTextBrush", 0xFF, 0x5A, 0x4A, 0xC2);
            Set(resources, "SelectionBackgroundBrush", 0x21, 0x74, 0x62, 0xE0);
            Set(resources, "SelectionSolidBrush", 0x55, 0x74, 0x62, 0xE0);
            Set(resources, "DividerBrush", 0x14, 0x14, 0x12, 0x1E);
            Set(resources, "GlyphBackgroundBrush", 0x1F, 0x74, 0x62, 0xE0);
            Set(resources, "BadgeBackgroundBrush", 0x1A, 0x74, 0x62, 0xE0);
            Set(resources, "BadgeBorderBrush", 0x42, 0x74, 0x62, 0xE0);
        }
    }

    private static void ApplyHighContrast(ResourceDictionary resources)
    {
        var background = SystemColors.WindowColor;
        var foreground = SystemColors.WindowTextColor;
        var highlight = SystemColors.HighlightColor;
        Set(resources, "PaletteBackgroundBrush", background);
        Set(resources, "PaletteBorderBrush", SystemColors.WindowTextColor, 0xA0);
        Set(resources, "PrimaryTextBrush", foreground);
        Set(resources, "SecondaryTextBrush", foreground, 0xCC);
        Set(resources, "PlaceholderTextBrush", foreground, 0x99);
        Set(resources, "AccentBrush", highlight);
        Set(resources, "AccentTextBrush", highlight);
        Set(resources, "SelectionBackgroundBrush", highlight, 0x55);
        Set(resources, "SelectionSolidBrush", highlight, 0x99);
        Set(resources, "DividerBrush", foreground, 0x66);
        Set(resources, "GlyphBackgroundBrush", highlight, 0x33);
        Set(resources, "BadgeBackgroundBrush", highlight, 0x22);
        Set(resources, "BadgeBorderBrush", highlight, 0xAA);
    }

    private static void Set(ResourceDictionary resources, string key, byte alpha, byte red, byte green, byte blue)
    {
        var brush = new SolidColorBrush(Color.FromArgb(alpha, red, green, blue));
        brush.Freeze();
        resources[key] = brush;
    }

    private static void Set(ResourceDictionary resources, string key, Color color, byte alpha = 0xFF)
    {
        Set(resources, key, alpha, color.R, color.G, color.B);
    }
}
