using System.IO;
using System.Runtime.InteropServices;
using System.Windows;

namespace Keyriven.App;

/// <summary>
/// Safe Windows clipboard text reader. Checks platform sensitive markers
/// (ExcludeClipboardContentFromMonitorProcessing, Clipboard Viewer Ignore,
/// CanIncludeInClipboardHistory / CanUploadToCloudClipboard zero, password
/// hints) before reading text; never bypasses OS clipboard access.
/// </summary>
internal static class WindowsClipboard
{
    private const string ExcludeFormat = "ExcludeClipboardContentFromMonitorProcessing";
    private const string ViewerIgnoreFormat = "Clipboard Viewer Ignore";
    private const string IncludeHistoryFormat = "CanIncludeInClipboardHistory";
    private const string UploadCloudFormat = "CanUploadToCloudClipboard";

    public static bool IsSensitive(IDataObject data, out string reason)
    {
        reason = "platform-sensitive";
        string[] formats;
        try
        {
            formats = data.GetFormats(false) ?? Array.Empty<string>();
        }
        catch (Exception)
        {
            // If format inspection fails, treat as sensitive rather than guessing.
            reason = "unreadable-formats";
            return true;
        }
        foreach (var format in formats)
        {
            if (Keyriven.Core.ClipboardSensitivity.IsSensitiveFormatName(format))
            {
                return true;
            }
        }
        if (FlagFormatIsZero(data, formats, IncludeHistoryFormat)
            || FlagFormatIsZero(data, formats, UploadCloudFormat))
        {
            reason = "platform-history-excluded";
            return true;
        }
        return false;
    }

    private static bool FlagFormatIsZero(IDataObject data, string[] formats, string formatName)
    {
        foreach (var format in formats)
        {
            if (!format.Equals(formatName, StringComparison.OrdinalIgnoreCase))
            {
                continue;
            }
            try
            {
                var value = data.GetData(formatName, false);
                if (value is int intValue)
                {
                    return intValue == 0;
                }
                if (value is uint uintValue)
                {
                    return uintValue == 0;
                }
                if (value is MemoryStream stream)
                {
                    var bytes = stream.ToArray();
                    if (bytes.Length >= 4)
                    {
                        var flag = BitConverter.ToUInt32(bytes, 0);
                        return flag == 0;
                    }
                }
                if (value is byte[] array && array.Length >= 4)
                {
                    return BitConverter.ToUInt32(array, 0) == 0;
                }
            }
            catch (Exception)
            {
                return true;
            }
        }
        return false;
    }

    public static Result<string> TryReadText(IDataObject? data)
    {
        if (data is null)
        {
            return Result<string>.Failure("Clipboard is unavailable");
        }
        if (IsSensitive(data, out _))
        {
            return Result<string>.Failure("Clipboard content is marked sensitive; not captured");
        }
        try
        {
            if (!data.GetDataPresent(DataFormats.UnicodeText, true))
            {
                return Result<string>.Failure("Clipboard has no plain text");
            }
            var text = data.GetData(DataFormats.UnicodeText, true) as string;
            if (string.IsNullOrWhiteSpace(text))
            {
                return Result<string>.Failure("Clipboard has no plain text");
            }
            return Result<string>.Success(text);
        }
        catch (Exception)
        {
            return Result<string>.Failure("Could not read the clipboard");
        }
    }

    public static Result<string> TryReadCurrent()
    {
        try
        {
            return TryReadText(Clipboard.GetDataObject());
        }
        catch (Exception)
        {
            return Result<string>.Failure("Could not read the clipboard");
        }
    }

    public readonly record struct Result<T>(bool Ok, T? Value, string? Error)
    {
        public static Result<T> Success(T value) => new(true, value, null);
        public static Result<T> Failure(string error) => new(false, default, error);
    }
}
