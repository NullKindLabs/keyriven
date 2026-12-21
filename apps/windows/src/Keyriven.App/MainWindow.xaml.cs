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
    private Forms.NotifyIcon? _trayIcon;
    private Forms.ContextMenuStrip? _trayMenu;
    private bool _filesReady;
    private bool _suppressTextChanged;
    private bool _aiShowing;
    private bool _exiting;
    private long _ignoreDeactivateUntil;

    public MainWindow()
    {
        InitializeComponent();
        _core = new KeyrivenCoreBridge(AppCatalog.UsagePath());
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
        CreateTrayIcon();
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
            var exitItem = new Forms.ToolStripMenuItem("Exit Keyriven");
            exitItem.Click += (_, _) => Dispatcher.BeginInvoke(new Action(ExitApplication));
            menu.Items.Add(openItem);
            menu.Items.Add(settingsItem);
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
        CancelAi();
        _suppressTextChanged = true;
        SearchBox.Text = string.Empty;
        _suppressTextChanged = false;
        Placeholder.Visibility = Visibility.Visible;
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
            preserveSelectionId: preserveSelectionId);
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
            _settingsWindow = new SettingsWindow(_aiSettings, _aiSecrets, _aiEnvironment);
            _settingsWindow.Closed += (_, _) => _settingsWindow = null;
        }
        _settingsWindow.Show();
        _settingsWindow.Activate();
        _settingsWindow.Focus();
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
        SystemParameters.StaticPropertyChanged -= SystemParameters_StaticPropertyChanged;
        CancelAi();
        _settingsWindow?.Close();
        _settingsWindow = null;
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
