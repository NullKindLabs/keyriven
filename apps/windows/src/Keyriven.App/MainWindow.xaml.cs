using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Automation.Peers;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Threading;
using Keyriven.Core;
using Drawing = System.Drawing;
using Forms = System.Windows.Forms;

namespace Keyriven.App;

/// <summary>
/// WPF presentation and native OS integration (window activation, positioning,
/// hotkey, tray, opening paths, clipboard). Search, ranking, calculator and
/// frecency are delegated to the shared Rust core through KeyrivenCoreBridge.
/// </summary>
public partial class MainWindow : Window
{
    private readonly KeyrivenCoreBridge _core;
    private readonly LauncherViewModel _viewModel;
    private readonly GlobalHotkey _hotkey = new();
    private readonly AiClient _aiClient;
    private readonly IAiSecretStore _aiSecrets;
    private readonly AiSettingsStore _aiSettings;
    private readonly Func<string, string?> _aiEnvironment;
    private readonly AiRequestTracker _aiTracker = new();
    private CancellationTokenSource? _aiCancellation;
    private SettingsWindow? _settingsWindow;
    private WindowManagementCoordinator? _windowManager;
    private WindowManagementSettingsWindow? _windowSettingsWindow;
    private Forms.NotifyIcon? _trayIcon;
    private Forms.ContextMenuStrip? _trayMenu;
    private bool _filesReady;
    private bool _suppressTextChanged;
    private bool _aiShowing;
    private bool _exiting;
    private long _ignoreDeactivateUntil;
    private CorePersonalization _personalization = new();
    private bool _contextOpen;
    private List<CoreContextAction> _contextActions = new();
    private int _contextIndex;
    private readonly List<Button> _contextButtons = new();
    private HwndSource? _hwndSource;
    private IntPtr _hwnd;
    private bool _clipboardListening;

    public MainWindow()
    {
        InitializeComponent();
        _core = new KeyrivenCoreBridge(AppCatalog.UsagePath());
        try
        {
            _personalization = _core.GetPersonalization();
        }
        catch (Exception)
        {
            _personalization = new CorePersonalization();
        }
        _viewModel = new LauncherViewModel(_core);
        _viewModel.AnnounceRequested += Announce;
        AiRuntimeEnvironment.Prepare();
        _aiEnvironment = AiRuntimeEnvironment.Lookup;
        _aiClient = new AiClient();
        _aiSecrets = new AiCredentialStore();
        _aiSettings = new AiSettingsStore();
        DataContext = _viewModel;

        SourceInitialized += MainWindow_SourceInitialized;
        Deactivated += MainWindow_Deactivated;
        Closing += MainWindow_Closing;
        SystemParameters.StaticPropertyChanged += SystemParameters_StaticPropertyChanged;
        InitializeCachedState();
    }

    // MARK: - Startup and background indexes

    private void InitializeCachedState()
    {
        var cachedApps = AppCatalog.LoadCache(AppCatalog.AppsCachePath());
        if (cachedApps is not null)
        {
            ApplyApps(cachedApps, refreshIfVisible: false);
        }
        var cachedFiles = FileIndex.LoadCache(AppCatalog.FilesCachePath());
        if (cachedFiles is not null)
        {
            ApplyFiles(cachedFiles, ready: true, refreshIfVisible: false);
        }
        Loaded += (_, _) => StartBackgroundIndexing();
    }

    private void StartBackgroundIndexing()
    {
        Task.Run(() =>
        {
            var apps = AppCatalog.Scan();
            AppCatalog.SaveCache(AppCatalog.AppsCachePath(), apps);
            Dispatcher.BeginInvoke(new Action(() => ApplyApps(apps, refreshIfVisible: true)));
        });

        Task.Run(() =>
        {
            var files = FileIndex.Scan();
            FileIndex.SaveCache(AppCatalog.FilesCachePath(), files);
            Dispatcher.BeginInvoke(new Action(() => ApplyFiles(files, ready: true, refreshIfVisible: true)));
        });
    }

    private void ApplyApps(IReadOnlyList<NativeApp> apps, bool refreshIfVisible)
    {
        try
        {
            _core.SetCatalog(apps.Select(app => app.ToCoreApp()));
        }
        catch (Exception)
        {
            // Keep the previous catalog; searching remains available.
        }
        if (refreshIfVisible && IsVisible)
        {
            RefreshResults(_viewModel.SelectedResult?.Id);
        }
    }

    private void ApplyFiles(IReadOnlyList<CoreFile> files, bool ready, bool refreshIfVisible)
    {
        try
        {
            _core.SetFiles(files);
            _filesReady = ready;
        }
        catch (Exception)
        {
            _filesReady = false;
        }
        if (refreshIfVisible && IsVisible)
        {
            RefreshResults(_viewModel.SelectedResult?.Id);
        }
    }

    // MARK: - Native window setup

    private void MainWindow_SourceInitialized(object? sender, EventArgs e)
    {
        var handle = new WindowInteropHelper(this).Handle;
        try
        {
            _hotkey.Attach(handle, ToggleLauncher);
        }
        catch (Exception)
        {
            // The palette still works without a global shortcut.
        }
        _viewModel.SetShortcut(_hotkey.Active);
        _hwnd = handle;
        _hwndSource = HwndSource.FromHwnd(handle);
        _hwndSource?.AddHook(WndProc);
        _windowManager = new WindowManagementCoordinator(_core);
        _windowManager.Attach(handle, _hotkey.Active?.Token);
        UpdateClipboardListener();
        CreateTrayIcon();
    }

    private IntPtr WndProc(IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam, ref bool handled)
    {
        if (msg == NativeMethods.WmClipboardUpdate)
        {
            CaptureClipboardUpdate();
        }
        return IntPtr.Zero;
    }

    private void CaptureClipboardUpdate()
    {
        if (_exiting
            || !_personalization.ClipboardEnabled
            || _personalization.ClipboardPaused)
        {
            return;
        }
        var read = WindowsClipboard.TryReadCurrent();
        var text = read.Value;
        if (!read.Ok || string.IsNullOrEmpty(text))
        {
            return;
        }
        var outcome = _core.ClipboardRecord(text, "windows");
        if (outcome.Recorded && IsVisible && SearchBox.Text.StartsWith("~", StringComparison.Ordinal))
        {
            RefreshResults(_viewModel.SelectedResult?.Id);
        }
    }

    private void UpdateClipboardListener()
    {
        if (_hwnd == IntPtr.Zero)
        {
            return;
        }
        var shouldListen = _personalization.ClipboardEnabled && !_personalization.ClipboardPaused;
        try
        {
            if (shouldListen && !_clipboardListening)
            {
                _clipboardListening = NativeMethods.AddClipboardFormatListener(_hwnd);
            }
            else if (!shouldListen && _clipboardListening)
            {
                NativeMethods.RemoveClipboardFormatListener(_hwnd);
                _clipboardListening = false;
            }
        }
        catch (Exception)
        {
            _clipboardListening = false;
        }
    }

    private void OnPersonalizationChanged()
    {
        try
        {
            _personalization = _core.GetPersonalization();
        }
        catch (Exception)
        {
            _personalization = new CorePersonalization();
        }
        _viewModel.ReloadPersonalization();
        UpdateClipboardListener();
        CloseContextPanel(refocus: false);
        if (IsVisible)
        {
            RefreshResults(_viewModel.SelectedResult?.Id);
        }
    }

    private void CreateTrayIcon()
    {
        try
        {
            var menu = new Forms.ContextMenuStrip();
            var openItem = new Forms.ToolStripMenuItem("Open Keyriven");
            openItem.Click += (_, _) => Dispatcher.BeginInvoke(new Action(ShowLauncher));
            var settingsItem = new Forms.ToolStripMenuItem("Settings…");
            settingsItem.Click += (_, _) => Dispatcher.BeginInvoke(new Action(OpenSettings));
            var windowsItem = new Forms.ToolStripMenuItem("Window Management…");
            windowsItem.Click += (_, _) => Dispatcher.BeginInvoke(new Action(OpenWindowManagementSettings));
            var exitItem = new Forms.ToolStripMenuItem("Exit Keyriven");
            exitItem.Click += (_, _) => Dispatcher.BeginInvoke(new Action(ExitApplication));
            menu.Items.Add(openItem);
            menu.Items.Add(settingsItem);
            menu.Items.Add(windowsItem);
            menu.Items.Add(new Forms.ToolStripSeparator());
            menu.Items.Add(exitItem);

            Drawing.Icon? icon = null;
            try
            {
                var processPath = Environment.ProcessPath;
                if (!string.IsNullOrEmpty(processPath))
                {
                    icon = Drawing.Icon.ExtractAssociatedIcon(processPath);
                }
            }
            catch (Exception)
            {
                icon = null;
            }

            var notifyIcon = new Forms.NotifyIcon
            {
                Text = "Keyriven",
                Icon = icon ?? Drawing.SystemIcons.Application,
                ContextMenuStrip = menu,
                Visible = true,
            };
            notifyIcon.MouseClick += (_, args) =>
            {
                if (args.Button == Forms.MouseButtons.Left)
                {
                    Dispatcher.BeginInvoke(new Action(ShowLauncher));
                }
            };
            _trayMenu = menu;
            _trayIcon = notifyIcon;
        }
        catch (Exception)
        {
            // Tray support is best-effort; Ctrl+Q and the hotkey still work.
        }
    }

    // MARK: - Show / hide / toggle

    public void ShowLauncher()
    {
        if (_exiting)
        {
            return;
        }
        ApplyTheme();
        _ignoreDeactivateUntil = Environment.TickCount64 + 250;
        CloseContextPanel(refocus: false);
        CancelAi();
        _suppressTextChanged = true;
        SearchBox.Text = string.Empty;
        _suppressTextChanged = false;
        Placeholder.Visibility = Visibility.Visible;
        try
        {
            if (_windowManager is not null && _windowManager.SettingsAndDefaults().Settings.Enabled)
            {
                _windowManager.RefreshSnapshot();
            }
        }
        catch (Exception)
        {
        }
        RefreshResults(preserveSelectionId: null);

        if (!IsVisible)
        {
            Show();
        }
        CenterOnActiveMonitor();
        Topmost = true;
        Activate();
        FocusSearchBox(selectAll: true);
    }

    public void HideLauncher()
    {
        if (!IsVisible)
        {
            return;
        }
        CloseContextPanel(refocus: false);
        CancelAi();
        Hide();
        _suppressTextChanged = true;
        SearchBox.Text = string.Empty;
        _suppressTextChanged = false;
        Placeholder.Visibility = Visibility.Visible;
        _viewModel.Clear();
    }

    public void ToggleLauncher()
    {
        if (IsVisible)
        {
            HideLauncher();
        }
        else
        {
            ShowLauncher();
        }
    }

    private void FocusSearchBox(bool selectAll)
    {
        Dispatcher.BeginInvoke(DispatcherPriority.Input, new Action(() =>
        {
            if (!IsVisible || _exiting)
            {
                return;
            }
            SearchBox.Focus();
            Keyboard.Focus(SearchBox);
            if (selectAll)
            {
                SearchBox.SelectAll();
            }
            else
            {
                SearchBox.CaretIndex = SearchBox.Text.Length;
            }
        }));
    }

    private void ApplyTheme()
    {
        if (Application.Current is not null)
        {
            ThemeManager.Apply(Application.Current.Resources);
        }
    }

    private void CenterOnActiveMonitor()
    {
        var handle = new WindowInteropHelper(this).Handle;
        if (handle == IntPtr.Zero)
        {
            return;
        }
        if (!NativeMethods.GetCursorPos(out var cursor))
        {
            return;
        }
        var monitor = NativeMethods.MonitorFromPoint(cursor, NativeMethods.MonitorDefaultToNearest);
        if (monitor == IntPtr.Zero)
        {
            return;
        }
        var monitorInfo = new NativeMethods.MONITORINFO
        {
            cbSize = Marshal.SizeOf<NativeMethods.MONITORINFO>(),
        };
        if (!NativeMethods.GetMonitorInfo(monitor, ref monitorInfo))
        {
            return;
        }
        if (!NativeMethods.GetWindowRect(handle, out var windowRect))
        {
            return;
        }

        var windowWidth = windowRect.Right - windowRect.Left;
        var windowHeight = windowRect.Bottom - windowRect.Top;
        var workWidth = monitorInfo.rcWork.Right - monitorInfo.rcWork.Left;
        var workHeight = monitorInfo.rcWork.Bottom - monitorInfo.rcWork.Top;
        var x = monitorInfo.rcWork.Left + (workWidth - windowWidth) / 2;
        var y = monitorInfo.rcWork.Top + (workHeight - windowHeight) / 2;
        NativeMethods.SetWindowPos(
            handle,
            IntPtr.Zero,
            x,
            y,
            0,
            0,
            NativeMethods.SwpNoSize | NativeMethods.SwpNoZOrder | NativeMethods.SwpNoActivate);
    }

    // MARK: - Search and keyboard interaction

    private void RefreshResults(string? preserveSelectionId)
    {
        if (_aiShowing)
        {
            return;
        }
        _viewModel.Refresh(
            SearchBox.Text,
            filesReady: _filesReady,
            useIndexedFiles: true,
            preserveSelectionId: preserveSelectionId,
            date: KeyrivenCoreBridge.LocalDateString());
    }

    private void SearchBox_TextChanged(object sender, TextChangedEventArgs e)
    {
        Placeholder.Visibility = string.IsNullOrEmpty(SearchBox.Text)
            ? Visibility.Visible
            : Visibility.Collapsed;
        if (_suppressTextChanged)
        {
            return;
        }
        CloseContextPanel(refocus: false);
        CancelAi();
        RefreshResults(preserveSelectionId: null);
    }

    private void Window_PreviewKeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key == Key.ImeProcessed)
        {
            return;
        }
        var modifiers = Keyboard.Modifiers;

        if (_contextOpen)
        {
            if (e.Key == Key.Escape)
            {
                CloseContextPanel();
                e.Handled = true;
                return;
            }
            if (e.Key == Key.Tab)
            {
                MoveContextSelection((modifiers & ModifierKeys.Shift) != 0 ? -1 : 1);
                e.Handled = true;
                return;
            }
            if (e.Key is Key.Right or Key.Down)
            {
                MoveContextSelection(1);
                e.Handled = true;
                return;
            }
            if (e.Key is Key.Left or Key.Up)
            {
                MoveContextSelection(-1);
                e.Handled = true;
                return;
            }
            if (e.Key == Key.Enter)
            {
                ActivateContextAction();
                e.Handled = true;
                return;
            }
            CloseContextPanel();
            // Fall through so typing/other shortcuts continue in the query box.
        }

        if (e.Key == Key.Tab && (modifiers & (ModifierKeys.Control | ModifierKeys.Alt)) == 0)
        {
            if (OpenContextActions())
            {
                e.Handled = true;
                return;
            }
        }
        if (e.Key == Key.Escape)
        {
            HideLauncher();
            e.Handled = true;
            return;
        }
        if (e.Key == Key.Up)
        {
            _viewModel.MoveSelection(-1);
            e.Handled = true;
            return;
        }
        if (e.Key == Key.Down)
        {
            _viewModel.MoveSelection(1);
            e.Handled = true;
            return;
        }
        if (e.Key == Key.PageUp)
        {
            _viewModel.MoveSelection(-5);
            e.Handled = true;
            return;
        }
        if (e.Key == Key.PageDown)
        {
            _viewModel.MoveSelection(5);
            e.Handled = true;
            return;
        }
        if (e.Key == Key.Enter)
        {
            if ((modifiers & ModifierKeys.Control) != 0 && (modifiers & ModifierKeys.Shift) != 0)
            {
                ExitApplication();
            }
            else
            {
                ActivateSelected();
            }
            e.Handled = true;
            return;
        }
        if ((modifiers & ModifierKeys.Control) != 0)
        {
            if (e.Key == Key.Q)
            {
                ExitApplication();
                e.Handled = true;
            }
            else if (e.Key == Key.N)
            {
                _viewModel.MoveSelection(1);
                e.Handled = true;
            }
            else if (e.Key == Key.P)
            {
                _viewModel.MoveSelection(-1);
                e.Handled = true;
            }
            else if (e.Key == Key.OemComma)
            {
                OpenSettings();
                e.Handled = true;
            }
        }
    }

    private void ResultsList_PreviewMouseLeftButtonUp(object sender, MouseButtonEventArgs e)
    {
        if (e.OriginalSource is not DependencyObject source)
        {
            return;
        }
        var container = ItemsControl.ContainerFromElement(ResultsList, source) as ListBoxItem;
        if (container?.DataContext is not ResultRow row || !row.Actionable || row.Result is null)
        {
            return;
        }
        if (_viewModel.SelectResult(row.Result))
        {
            ActivateSelected();
            e.Handled = true;
        }
    }

    private bool OpenContextActions()
    {
        var result = _viewModel.SelectedResult;
        if (result is null || !result.Actionable)
        {
            return false;
        }
        var actions = result.Kind == "window"
            ? _core.WmContextActions(result.Value)
                .Where(a => a.Enabled)
                .Select(a => new CoreContextAction { Id = a.Id, Label = a.Label, Kind = a.Kind })
                .ToList()
            : KeyrivenCoreBridge.ContextActions(result, _viewModel.IsFavorite(result));
        if (actions.Count == 0)
        {
            return false;
        }
        _contextActions = actions;
        _contextIndex = 0;
        _contextOpen = true;
        _contextButtons.Clear();
        ActionPanelButtons.Children.Clear();
        ActionPanelTitle.Text = result.Title;
        for (var index = 0; index < actions.Count; index++)
        {
            var action = actions[index];
            var button = new Button
            {
                Content = action.Label,
                Tag = index,
                Focusable = false,
                Margin = new Thickness(0, 2, 0, 2),
                Padding = new Thickness(10, 6, 10, 6),
                HorizontalContentAlignment = HorizontalAlignment.Left,
            };
            button.SetResourceReference(Control.ForegroundProperty, "PrimaryTextBrush");
            button.SetResourceReference(Control.BorderBrushProperty, "PaletteBorderBrush");
            System.Windows.Automation.AutomationProperties.SetName(button, action.Label);
            button.Click += ContextActionButton_Click;
            ActionPanelButtons.Children.Add(button);
            _contextButtons.Add(button);
        }
        ActionPanel.Visibility = Visibility.Visible;
        _viewModel.SetFooterHint("↑↓ Choose   Enter Select   Esc Close");
        UpdateContextButtonStyles(announce: true);
        return true;
    }

    private void CloseContextPanel(bool refocus = true)
    {
        if (!_contextOpen)
        {
            return;
        }
        _contextOpen = false;
        ActionPanel.Visibility = Visibility.Collapsed;
        ActionPanelButtons.Children.Clear();
        _contextButtons.Clear();
        _contextActions.Clear();
        _contextIndex = 0;
        _viewModel.RefreshFooter();
        if (refocus && IsVisible)
        {
            FocusSearchBox(selectAll: false);
        }
    }

    private void MoveContextSelection(int delta)
    {
        if (!_contextOpen || _contextActions.Count == 0)
        {
            return;
        }
        var count = _contextActions.Count;
        _contextIndex = ((_contextIndex + delta) % count + count) % count;
        UpdateContextButtonStyles(announce: true);
    }

    private void UpdateContextButtonStyles(bool announce)
    {
        for (var index = 0; index < _contextButtons.Count; index++)
        {
            var button = _contextButtons[index];
            if (index == _contextIndex)
            {
                button.SetResourceReference(Control.BackgroundProperty, "SelectionBackgroundBrush");
                button.SetResourceReference(Control.BorderBrushProperty, "AccentBrush");
                button.BorderThickness = new Thickness(1);
                button.FontWeight = FontWeights.SemiBold;
            }
            else
            {
                button.SetResourceReference(Control.BackgroundProperty, "PaletteBackgroundBrush");
                button.SetResourceReference(Control.BorderBrushProperty, "PaletteBorderBrush");
                button.BorderThickness = new Thickness(1);
                button.FontWeight = FontWeights.Normal;
            }
        }
        if (announce && _contextActions.Count > 0 && _contextActions.Count > _contextIndex)
        {
            Announce($"Action {_contextIndex + 1} of {_contextActions.Count}: {_contextActions[_contextIndex].Label}");
        }
    }

    private void ContextActionButton_Click(object sender, RoutedEventArgs e)
    {
        if (sender is Button { Tag: int index } && index >= 0 && index < _contextActions.Count)
        {
            _contextIndex = index;
            ActivateContextAction();
        }
    }

    private void ActivateContextAction()
    {
        if (!_contextOpen || _contextActions.Count == 0 || _contextIndex >= _contextActions.Count)
        {
            return;
        }
        var action = _contextActions[_contextIndex];
        var result = _viewModel.SelectedResult;
        CloseContextPanel(refocus: false);
        if (result is null)
        {
            return;
        }
        switch (action.Kind)
        {
            case "open_app":
            case "open_file":
                ActivateSelected();
                break;
            case "open_url":
                try
                {
                    if (!Uri.TryCreate(result.Value, UriKind.Absolute, out var uri)
                        || (uri.Scheme != Uri.UriSchemeHttp && uri.Scheme != Uri.UriSchemeHttps))
                    {
                        ShowError("Could not open link", "The quicklink URL is not a valid http/https URL.");
                        break;
                    }
                    Process.Start(new ProcessStartInfo { FileName = uri.AbsoluteUri, UseShellExecute = true });
                    HideLauncher();
                }
                catch (Exception ex)
                {
                    ShowError("Could not open link", ex.Message);
                }
                break;
            case "copy":
            case "copy_path":
            case "copy_url":
                try
                {
                    Clipboard.SetText(result.Value);
                    HideLauncher();
                }
                catch (Exception ex)
                {
                    ShowError("Could not copy the result", ex.Message);
                }
                break;
            case "reveal_file":
                try
                {
                    Process.Start(new ProcessStartInfo
                    {
                        FileName = "explorer.exe",
                        Arguments = "/select,\"" + result.Value + "\"",
                        UseShellExecute = true,
                    });
                    HideLauncher();
                }
                catch (Exception ex)
                {
                    ShowError("Could not reveal the file", ex.Message);
                }
                break;
            case "open_command":
                OpenCommand(result);
                break;
            case "pin_clipboard":
            case "unpin_clipboard":
                if (TryClipboardEntryId(result, out var pinId))
                {
                    try
                    {
                        var pinned = action.Kind == "pin_clipboard";
                        _core.ClipboardPin(pinId, pinned);
                        RefreshResults(result.Id);
                        Announce(pinned ? "Pinned clipboard entry" : "Unpinned clipboard entry");
                        FocusSearchBox(selectAll: false);
                    }
                    catch (Exception ex)
                    {
                        ShowError("Could not update clipboard entry", ex.Message);
                    }
                }
                break;
            case "delete_clipboard":
                if (TryClipboardEntryId(result, out var deleteId))
                {
                    try
                    {
                        _core.ClipboardDelete(deleteId);
                        RefreshResults(preserveSelectionId: null);
                        Announce("Deleted clipboard entry");
                        FocusSearchBox(selectAll: false);
                    }
                    catch (Exception ex)
                    {
                        ShowError("Could not delete clipboard entry", ex.Message);
                    }
                }
                break;
            case "clear_clipboard":
                ConfirmClearClipboardHistory();
                break;
            case "preview":
                ShowPreview(result.Title, result.Value);
                break;
            case "add_favorite":
            case "remove_favorite":
                _viewModel.ToggleFavorite(result, out var favoriteMessage);
                _personalization = _viewModel.Personalization;
                RefreshResults(result.Id);
                Announce(favoriteMessage);
                FocusSearchBox(selectAll: false);
                break;
            case "focus_window":
            case "minimize_window":
            case "close_window":
            case "snap_left":
            case "snap_right":
            case "snap_top":
            case "snap_bottom":
            case "snap_top_left":
            case "snap_top_right":
            case "snap_bottom_left":
            case "snap_bottom_right":
            case "maximize":
            case "center":
            case "restore":
            case "next_monitor":
                if (result.Kind == "window")
                {
                    var wmError = _windowManager?.PerformAction(result.Value, action.Kind);
                    if (!string.IsNullOrEmpty(wmError))
                    {
                        ShowError("Window action unavailable", wmError);
                    }
                    else
                    {
                        HideLauncher();
                    }
                }
                break;
        }
    }

    private static bool TryClipboardEntryId(CoreResult result, out string id)
    {
        const string prefix = "clipboard:";
        if (result.Kind == "clipboard" && result.Id.StartsWith(prefix, StringComparison.Ordinal))
        {
            id = result.Id[prefix.Length..];
            return id.Length > 0;
        }
        id = string.Empty;
        return false;
    }

    private void OpenCommand(CoreResult result)
    {
        if (result.Kind != "command" || string.IsNullOrEmpty(result.Value))
        {
            return;
        }
        CloseContextPanel(refocus: false);
        CancelAi();
        _suppressTextChanged = true;
        SearchBox.Text = result.Value;
        _suppressTextChanged = false;
        Placeholder.Visibility = string.IsNullOrEmpty(SearchBox.Text)
            ? Visibility.Visible
            : Visibility.Collapsed;
        SearchBox.CaretIndex = SearchBox.Text.Length;
        RefreshResults(preserveSelectionId: null);
        _viewModel.RecordUse(result);
        FocusSearchBox(selectAll: false);
        Announce("Opened " + result.Title);
    }

    private void ConfirmClearClipboardHistory()
    {
        _ignoreDeactivateUntil = Environment.TickCount64 + 800;
        var answer = MessageBox.Show(
            this,
            "This removes all saved clipboard entries, including pinned entries from this PC? This cannot be undone.",
            "Clear Clipboard History",
            MessageBoxButton.YesNo,
            MessageBoxImage.Warning);
        _ignoreDeactivateUntil = Environment.TickCount64 + 200;
        if (answer != MessageBoxResult.Yes)
        {
            FocusSearchBox(selectAll: false);
            return;
        }
        try
        {
            var cleared = _core.ClipboardClear();
            RefreshResults(preserveSelectionId: null);
            Announce(cleared == 0 ? "Clipboard history was already empty" : "Cleared clipboard history");
        }
        catch (Exception ex)
        {
            ShowError("Could not clear clipboard history", ex.Message);
        }
        FocusSearchBox(selectAll: false);
    }

    private void ShowPreview(string title, string text)
    {
        _ignoreDeactivateUntil = Environment.TickCount64 + 800;
        var preview = new Window
        {
            Owner = this,
            Title = "Preview — " + title,
            Width = 540,
            Height = 380,
            WindowStartupLocation = WindowStartupLocation.CenterOwner,
            ShowInTaskbar = false,
            ResizeMode = ResizeMode.CanResize,
        };
        var grid = new Grid { Margin = new Thickness(14) };
        grid.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) });
        grid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        var box = new TextBox
        {
            Text = text,
            IsReadOnly = true,
            TextWrapping = TextWrapping.Wrap,
            AcceptsReturn = true,
            VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
            VerticalAlignment = VerticalAlignment.Stretch,
        };
        System.Windows.Automation.AutomationProperties.SetName(box, "Preview text");
        Grid.SetRow(box, 0);
        grid.Children.Add(box);
        var buttons = new StackPanel
        {
            Orientation = Orientation.Horizontal,
            HorizontalAlignment = HorizontalAlignment.Right,
            Margin = new Thickness(0, 10, 0, 0),
        };
        var copy = new Button { Content = "Copy", Padding = new Thickness(14, 5, 14, 5) };
        System.Windows.Automation.AutomationProperties.SetName(copy, "Copy preview text");
        copy.Click += (_, _) =>
        {
            try
            {
                Clipboard.SetText(text);
            }
            catch (Exception)
            {
            }
            preview.Close();
        };
        var close = new Button { Content = "Close", Padding = new Thickness(14, 5, 14, 5), Margin = new Thickness(8, 0, 0, 0) };
        System.Windows.Automation.AutomationProperties.SetName(close, "Close preview");
        close.Click += (_, _) => preview.Close();
        buttons.Children.Add(copy);
        buttons.Children.Add(close);
        Grid.SetRow(buttons, 1);
        grid.Children.Add(buttons);
        preview.Content = grid;
        preview.ShowDialog();
        _ignoreDeactivateUntil = Environment.TickCount64 + 200;
        if (IsVisible && !_exiting)
        {
            Activate();
            FocusSearchBox(selectAll: false);
        }
    }

    private void ActivateSelected()
    {
        var result = _viewModel.SelectedResult;
        if (result is null || !result.Actionable)
        {
            return;
        }
        switch (result.Action)
        {
            case "launch_app":
            case "open_file":
                if (TryOpen(result.Value))
                {
                    _viewModel.RecordUse(result);
                    HideLauncher();
                }
                else
                {
                    ShowError("Could not open " + result.Title, "The item may have been moved or removed.");
                }
                break;
            case "open_url":
                try
                {
                    if (!Uri.TryCreate(result.Value, UriKind.Absolute, out var uri)
                        || (uri.Scheme != Uri.UriSchemeHttp && uri.Scheme != Uri.UriSchemeHttps))
                    {
                        ShowError("Could not open link", "The quicklink URL is not a valid http/https URL.");
                        break;
                    }
                    Process.Start(new ProcessStartInfo { FileName = uri.AbsoluteUri, UseShellExecute = true });
                    HideLauncher();
                }
                catch (Exception ex)
                {
                    ShowError("Could not open link", ex.Message);
                }
                break;
            case "open_command":
                OpenCommand(result);
                break;
            case "focus_window":
                var focusError = _windowManager?.PerformAction(result.Value, "focus_window");
                if (!string.IsNullOrEmpty(focusError))
                {
                    ShowError("Window action unavailable", focusError);
                }
                else
                {
                    HideLauncher();
                }
                break;
            case "ask_ai":
                SubmitAi(result.Value);
                break;
            case "copy":
                try
                {
                    Clipboard.SetText(result.Value);
                    HideLauncher();
                }
                catch (Exception ex)
                {
                    ShowError("Could not copy the result", ex.Message);
                }
                break;
        }
    }

    // MARK: - BYOK AI and settings

    private void OpenSettings()
    {
        if (_exiting)
        {
            return;
        }
        if (IsVisible)
        {
            HideLauncher();
        }
        else
        {
            CancelAi();
        }
        if (_settingsWindow is null)
        {
            _settingsWindow = new SettingsWindow(
                _aiSettings,
                _aiSecrets,
                _aiEnvironment,
                _core,
                OnPersonalizationChanged);
            _settingsWindow.Closed += (_, _) => _settingsWindow = null;
        }
        _settingsWindow.Show();
        _settingsWindow.Activate();
        _settingsWindow.Focus();
    }

    private void OpenWindowManagementSettings()
    {
        if (_exiting || _windowManager is null)
        {
            return;
        }
        if (IsVisible)
        {
            HideLauncher();
        }
        if (_windowSettingsWindow is null)
        {
            _windowSettingsWindow = new WindowManagementSettingsWindow(_windowManager);
            _windowSettingsWindow.Closed += (_, _) => _windowSettingsWindow = null;
        }
        _windowSettingsWindow.Show();
        _windowSettingsWindow.Activate();
        _windowSettingsWindow.Focus();
    }

    private void CancelAi()
    {
        _aiTracker.Invalidate();
        var cancellation = _aiCancellation;
        _aiCancellation = null;
        if (cancellation is not null)
        {
            cancellation.Cancel();
            cancellation.Dispose();
        }
        _aiShowing = false;
    }

    private void SubmitAi(string question)
    {
        if (string.IsNullOrWhiteSpace(question) || _aiTracker.IsPending)
        {
            return;
        }
        var submittedText = SearchBox.Text;
        var query = submittedText.Trim();
        if (!query.StartsWith('?'))
        {
            return;
        }
        var config = AiConfigResolver.Resolve(_aiSettings.Load(), _aiSecrets, _aiEnvironment);
        if (string.IsNullOrWhiteSpace(config.ApiKey))
        {
            _aiShowing = true;
            _viewModel.ShowAiFailure(KeyrivenAi.MissingKeyMessage);
            Announce("AI request failed. " + KeyrivenAi.MissingKeyMessage);
            return;
        }
        var generation = _aiTracker.Begin();
        _aiShowing = true;
        _viewModel.ShowAiPending();
        Announce("Asking AI provider.");
        var cancellation = new CancellationTokenSource();
        _aiCancellation = cancellation;
        _ = RunAiAsync(query, config, generation, submittedText, cancellation);
    }

    private async Task RunAiAsync(
        string query,
        AiConfig config,
        ulong generation,
        string submittedText,
        CancellationTokenSource cancellation)
    {
        try
        {
            var answer = await _aiClient.AskAsync(query, config, cancellation.Token).ConfigureAwait(false);
            _ = Dispatcher.BeginInvoke(new Action(() =>
            {
                if (!ReferenceEquals(_aiCancellation, cancellation)
                    || !_aiTracker.Complete(generation))
                {
                    return;
                }
                _aiCancellation = null;
                cancellation.Dispose();
                if (SearchBox.Text != submittedText)
                {
                    return;
                }
                _aiShowing = true;
                _viewModel.ShowAiAnswer(answer);
                Announce("AI answer ready. Press Enter to copy.");
            }));
        }
        catch (OperationCanceledException)
        {
            // Query change/hide cancelled the request; stale completions are ignored.
        }
        catch (AiException ex)
        {
            _ = Dispatcher.BeginInvoke(new Action(() =>
            {
                if (!ReferenceEquals(_aiCancellation, cancellation)
                    || !_aiTracker.Complete(generation))
                {
                    return;
                }
                _aiCancellation = null;
                cancellation.Dispose();
                if (SearchBox.Text != submittedText)
                {
                    return;
                }
                _aiShowing = true;
                _viewModel.ShowAiFailure(ex.Message);
                Announce("AI request failed. " + ex.Message);
            }));
        }
        catch (Exception)
        {
            _ = Dispatcher.BeginInvoke(new Action(() =>
            {
                if (!ReferenceEquals(_aiCancellation, cancellation)
                    || !_aiTracker.Complete(generation))
                {
                    return;
                }
                _aiCancellation = null;
                cancellation.Dispose();
                if (SearchBox.Text != submittedText)
                {
                    return;
                }
                _aiShowing = true;
                _viewModel.ShowAiFailure("AI request failed: unexpected error");
                Announce("AI request failed: unexpected error");
            }));
        }
    }

    private static bool TryOpen(string path)
    {
        if (string.IsNullOrWhiteSpace(path))
        {
            return false;
        }
        try
        {
            Process.Start(new ProcessStartInfo
            {
                FileName = path,
                UseShellExecute = true,
            });
            return true;
        }
        catch (Exception)
        {
            return false;
        }
    }

    private void ShowError(string title, string message)
    {
        _ignoreDeactivateUntil = Environment.TickCount64 + 800;
        MessageBox.Show(this, message, title, MessageBoxButton.OK, MessageBoxImage.Warning);
        if (IsVisible && !_exiting)
        {
            _ignoreDeactivateUntil = Environment.TickCount64 + 200;
            Activate();
            FocusSearchBox(selectAll: false);
        }
    }

    private void Announce(string text)
    {
        Announcer.Text = text;
        var peer = UIElementAutomationPeer.FromElement(Announcer)
            ?? UIElementAutomationPeer.CreatePeerForElement(Announcer);
        peer?.RaiseAutomationEvent(AutomationEvents.LiveRegionChanged);
    }

    // MARK: - Theme, deactivation and shutdown

    private void SystemParameters_StaticPropertyChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName is nameof(SystemParameters.HighContrast) or nameof(SystemParameters.WorkArea))
        {
            _ = Dispatcher.BeginInvoke(new Action(() =>
            {
                if (!IsVisible)
                {
                    return;
                }
                ApplyTheme();
                if (e.PropertyName == nameof(SystemParameters.WorkArea))
                {
                    CenterOnActiveMonitor();
                }
            }));
        }
    }

    private void MainWindow_Deactivated(object? sender, EventArgs e)
    {
        if (_exiting || Environment.TickCount64 < _ignoreDeactivateUntil)
        {
            return;
        }
        HideLauncher();
    }

    private void MainWindow_Closing(object? sender, CancelEventArgs e)
    {
        if (_exiting)
        {
            return;
        }
        e.Cancel = true;
        HideLauncher();
    }

    public void ExitApplication()
    {
        if (_exiting)
        {
            return;
        }
        _exiting = true;
        if (_clipboardListening && _hwnd != IntPtr.Zero)
        {
            try
            {
                NativeMethods.RemoveClipboardFormatListener(_hwnd);
            }
            catch (Exception)
            {
            }
            _clipboardListening = false;
        }
        _hwndSource?.RemoveHook(WndProc);
        _hwndSource = null;
        SystemParameters.StaticPropertyChanged -= SystemParameters_StaticPropertyChanged;
        CancelAi();
        _settingsWindow?.Close();
        _settingsWindow = null;
        _windowSettingsWindow?.Close();
        _windowSettingsWindow = null;
        _windowManager?.Dispose();
        _windowManager = null;
        _aiClient.Dispose();
        _hotkey.Dispose();
        if (_trayIcon is not null)
        {
            _trayIcon.Visible = false;
            _trayIcon.Dispose();
            _trayIcon = null;
        }
        _trayMenu?.Dispose();
        _trayMenu = null;
        _core.Dispose();
        Close();
        Application.Current.Shutdown(0);
    }
}
