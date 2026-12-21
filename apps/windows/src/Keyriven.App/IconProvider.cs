using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using Keyriven.Core;

namespace Keyriven.App;

/// <summary>Loads real shell icons for apps, shortcuts and files.</summary>
public sealed class IconProvider
{
    public static IconProvider Shared { get; } = new();

    private const uint ShgfiIcon = 0x0100;
    private const uint ShgfiLargeIcon = 0x0000;

    private readonly Dictionary<string, ImageSource?> _cache = new(StringComparer.OrdinalIgnoreCase);

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct ShFileInfo
    {
        public IntPtr hIcon;
        public int iIcon;
        public uint dwAttributes;

        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 260)]
        public string szDisplayName;

        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 80)]
        public string szTypeName;
    }

    [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
    private static extern IntPtr SHGetFileInfo(
        string pszPath,
        uint dwFileAttributes,
        out ShFileInfo psfi,
        uint cbFileInfo,
        uint uFlags);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool DestroyIcon(IntPtr hIcon);

    public ImageSource? GetIcon(CoreResult result)
    {
        if (result.Kind is not ("app" or "file"))
        {
            return null;
        }
        var path = string.IsNullOrWhiteSpace(result.IconRef) ? result.Value : result.IconRef;
        if (string.IsNullOrWhiteSpace(path))
        {
            return null;
        }
        if (_cache.TryGetValue(path, out var cached))
        {
            return cached;
        }

        ImageSource? image = null;
        try
        {
            var info = new ShFileInfo();
            var size = (uint)Marshal.SizeOf(typeof(ShFileInfo));
            var resultPointer = SHGetFileInfo(path, 0, out info, size, ShgfiIcon | ShgfiLargeIcon);
            if (resultPointer != IntPtr.Zero && info.hIcon != IntPtr.Zero)
            {
                try
                {
                    var source = Imaging.CreateBitmapSourceFromHIcon(
                        info.hIcon,
                        Int32Rect.Empty,
                        BitmapSizeOptions.FromEmptyOptions());
                    source.Freeze();
                    image = source;
                }
                finally
                {
                    DestroyIcon(info.hIcon);
                }
            }
        }
        catch (Exception)
        {
            image = null;
        }

        if (_cache.Count > 256)
        {
            _cache.Clear();
        }
        _cache[path] = image;
        return image;
    }
}
