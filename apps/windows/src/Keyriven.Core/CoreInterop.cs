using System.Reflection;
using System.Runtime.InteropServices;

namespace Keyriven.Core;

/// <summary>
/// P/Invoke surface for the shared Rust core. The native library is loaded
/// from KEYRIVEN_CORE_LIBRARY when set, otherwise from the application folder
/// (keyriven_core.dll on Windows). No shell or external process is involved.
/// </summary>
internal static class CoreInterop
{
    private const string LibraryName = "keyriven_core";
    private static readonly string[] CandidateNames =
    {
        "keyriven_core.dll",
        "libkeyriven_core.dylib",
        "libkeyriven_core.so",
    };

    static CoreInterop()
    {
        NativeLibrary.SetDllImportResolver(typeof(CoreInterop).Assembly, Resolve);
    }

    private static IntPtr Resolve(string libraryName, Assembly assembly, DllImportSearchPath? searchPath)
    {
        if (!string.Equals(libraryName, LibraryName, StringComparison.Ordinal))
        {
            return IntPtr.Zero;
        }

        var explicitPath = Environment.GetEnvironmentVariable("KEYRIVEN_CORE_LIBRARY");
        if (!string.IsNullOrWhiteSpace(explicitPath) && File.Exists(explicitPath))
        {
            return NativeLibrary.Load(explicitPath);
        }

        foreach (var name in CandidateNames)
        {
            var candidate = Path.Combine(AppContext.BaseDirectory, name);
            if (File.Exists(candidate))
            {
                return NativeLibrary.Load(candidate);
            }
        }

        return IntPtr.Zero;
    }

    [DllImport(LibraryName, EntryPoint = "keyriven_core_new", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern IntPtr keyriven_core_new([MarshalAs(UnmanagedType.LPUTF8Str)] string? usagePath);

    [DllImport(LibraryName, EntryPoint = "keyriven_core_free", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern void keyriven_core_free(IntPtr core);

    [DllImport(LibraryName, EntryPoint = "keyriven_core_version", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern IntPtr keyriven_core_version();

    [DllImport(LibraryName, EntryPoint = "keyriven_core_set_catalog", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern int keyriven_core_set_catalog(
        IntPtr core,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string catalogJson);

    [DllImport(LibraryName, EntryPoint = "keyriven_core_set_files", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern int keyriven_core_set_files(
        IntPtr core,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string filesJson);

    [DllImport(LibraryName, EntryPoint = "keyriven_core_search", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern IntPtr keyriven_core_search(
        IntPtr core,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string requestJson);

    [DllImport(LibraryName, EntryPoint = "keyriven_core_record_use", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern int keyriven_core_record_use(
        IntPtr core,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string kind,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string identifier,
        ulong nowEpochSecs);

    [DllImport(LibraryName, EntryPoint = "keyriven_core_ai_defaults", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern IntPtr keyriven_core_ai_defaults();

    [DllImport(LibraryName, EntryPoint = "keyriven_core_ai_prepare", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern IntPtr keyriven_core_ai_prepare(
        [MarshalAs(UnmanagedType.LPUTF8Str)] string requestJson);

    [DllImport(LibraryName, EntryPoint = "keyriven_core_ai_parse_response", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern IntPtr keyriven_core_ai_parse_response(
        [MarshalAs(UnmanagedType.LPUTF8Str)] string responseBody);

    [DllImport(LibraryName, EntryPoint = "keyriven_core_ai_http_error", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern IntPtr keyriven_core_ai_http_error(
        uint status,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string responseBody);

    [DllImport(LibraryName, EntryPoint = "keyriven_core_personalization_get", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern IntPtr keyriven_core_personalization_get(IntPtr core);

    [DllImport(LibraryName, EntryPoint = "keyriven_core_personalization_set", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern IntPtr keyriven_core_personalization_set(
        IntPtr core,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string json);

    [DllImport(LibraryName, EntryPoint = "keyriven_core_favorite_toggle", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern IntPtr keyriven_core_favorite_toggle(
        IntPtr core,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string kind,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string key);

    [DllImport(LibraryName, EntryPoint = "keyriven_core_context_actions", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern IntPtr keyriven_core_context_actions(
        [MarshalAs(UnmanagedType.LPUTF8Str)] string requestJson);

    [DllImport(LibraryName, EntryPoint = "keyriven_core_clipboard_record", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern IntPtr keyriven_core_clipboard_record(
        IntPtr core,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string text,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string source,
        int sensitive,
        ulong nowEpochSecs);

    [DllImport(LibraryName, EntryPoint = "keyriven_core_clipboard_list", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern IntPtr keyriven_core_clipboard_list(
        IntPtr core,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string queryJson);

    [DllImport(LibraryName, EntryPoint = "keyriven_core_clipboard_pin", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern IntPtr keyriven_core_clipboard_pin(
        IntPtr core,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string id,
        int pinned);

    [DllImport(LibraryName, EntryPoint = "keyriven_core_clipboard_delete", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern IntPtr keyriven_core_clipboard_delete(
        IntPtr core,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string id);

    [DllImport(LibraryName, EntryPoint = "keyriven_core_clipboard_clear", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern IntPtr keyriven_core_clipboard_clear(IntPtr core);

    [DllImport(LibraryName, EntryPoint = "keyriven_core_wm_settings_get", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern IntPtr keyriven_core_wm_settings_get(
        IntPtr core,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string? requestJson);

    [DllImport(LibraryName, EntryPoint = "keyriven_core_wm_settings_set", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern IntPtr keyriven_core_wm_settings_set(
        IntPtr core,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string json);

    [DllImport(LibraryName, EntryPoint = "keyriven_core_wm_capabilities", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern IntPtr keyriven_core_wm_capabilities(
        IntPtr core,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string requestJson);

    [DllImport(LibraryName, EntryPoint = "keyriven_core_wm_set_snapshot", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern IntPtr keyriven_core_wm_set_snapshot(
        IntPtr core,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string snapshotJson);

    [DllImport(LibraryName, EntryPoint = "keyriven_core_wm_plan_shortcuts", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern IntPtr keyriven_core_wm_plan_shortcuts(
        IntPtr core,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string requestJson);

    [DllImport(LibraryName, EntryPoint = "keyriven_core_wm_plan_action", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern IntPtr keyriven_core_wm_plan_action(
        IntPtr core,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string requestJson);

    [DllImport(LibraryName, EntryPoint = "keyriven_core_wm_switcher", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern IntPtr keyriven_core_wm_switcher(
        IntPtr core,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string requestJson);

    [DllImport(LibraryName, EntryPoint = "keyriven_core_wm_context_actions", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern IntPtr keyriven_core_wm_context_actions(
        IntPtr core,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string windowId);

    [DllImport(LibraryName, EntryPoint = "keyriven_core_wm_search", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern IntPtr keyriven_core_wm_search(
        IntPtr core,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string requestJson);

    [DllImport(LibraryName, EntryPoint = "keyriven_core_string_free", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern void keyriven_core_string_free(IntPtr value);
}
