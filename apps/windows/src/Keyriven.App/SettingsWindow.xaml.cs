using System.Windows;
using System.Windows.Automation;
using System.Windows.Automation.Peers;
using System.Windows.Controls;
using System.Windows.Media;
using Keyriven.Core;

namespace Keyriven.App;

/// <summary>
/// Accessible native settings for the optional BYOK AI endpoint/model and
/// secure key storage, local quicklinks/snippets, and opt-in clipboard history.
/// The key is only written to Windows Credential Manager (or supplied via
/// environment) and is never shown again or written to disk.
/// </summary>
public partial class SettingsWindow : Window
{
    private readonly AiSettingsStore _settingsStore;
    private readonly IAiSecretStore _secretStore;
    private readonly Func<string, string?> _environment;
    private readonly KeyrivenCoreBridge? _core;
    private readonly Action? _onPersonalizationChanged;
    private bool _ready;

    public SettingsWindow()
        : this(new AiSettingsStore(), new AiCredentialStore(), AiRuntimeEnvironment.Lookup)
    {
    }

    public SettingsWindow(
        AiSettingsStore settingsStore,
        IAiSecretStore secretStore,
        Func<string, string?>? environment = null,
        KeyrivenCoreBridge? core = null,
        Action? onPersonalizationChanged = null)
    {
        InitializeComponent();
        _settingsStore = settingsStore;
        _secretStore = secretStore;
        _environment = environment ?? AiRuntimeEnvironment.Lookup;
        _core = core;
        _onPersonalizationChanged = onPersonalizationChanged;
        RefreshDisplay();
        _ready = true;
        RefreshLauncherDisplay();
    }

    public void RefreshDisplay()
    {
        var settings = _settingsStore.Load();
        BaseUrlBox.Text = settings.BaseUrl;
        ModelBox.Text = settings.Model;
        KeyBox.Clear();
        var config = AiConfigResolver.Resolve(settings, _secretStore, _environment);
        switch (config.KeySource)
        {
            case AiKeySource.KeyrivenEnvironment:
                SetStatus("API key: using environment variable KEYRIVEN_AI_API_KEY (overrides stored key).", error: false);
                break;
            case AiKeySource.OpenAiEnvironment:
                SetStatus("API key: using environment variable OPENAI_API_KEY (overrides stored key).", error: false);
                break;
            case AiKeySource.SecureStore:
                SetStatus("API key: stored securely in Windows Credential Manager.", error: false);
                break;
            default:
                SetStatus("API key: not set. Enter one here or set KEYRIVEN_AI_API_KEY.", error: false);
                break;
        }
    }

    public void SaveSettings()
    {
        var baseUrl = BaseUrlBox.Text.Trim();
        var model = ModelBox.Text.Trim();
        var error = AiSettings.ValidateBaseUrl(baseUrl) ?? AiSettings.ValidateModel(model);
        if (error is not null)
        {
            SetStatus(error, error: true);
            return;
        }
        var key = KeyBox.Password.Trim();
        if (key.Length > 0)
        {
            try
            {
                _secretStore.SaveKey(key);
            }
            catch (Exception ex)
            {
                SetStatus("Could not store the API key securely: " + ex.Message, error: true);
                return;
            }
        }
        try
        {
            _settingsStore.Save(new AiSettings(baseUrl, model));
        }
        catch (Exception ex)
        {
            SetStatus("Could not save AI settings: " + ex.Message, error: true);
            return;
        }
        KeyBox.Clear();
        RefreshDisplay();
        SetStatus("AI settings saved.", error: false);
    }

    public void RemoveKey()
    {
        try
        {
            _secretStore.DeleteKey();
        }
        catch (Exception ex)
        {
            SetStatus("Could not remove the stored API key: " + ex.Message, error: true);
            return;
        }
        KeyBox.Clear();
        RefreshDisplay();
        SetStatus("Stored AI key removed.", error: false);
    }

    private void SetStatus(string text, bool error)
    {
        StatusText.Text = text;
        StatusText.Foreground = error ? Brushes.Firebrick : SystemColors.GrayTextBrush;
        Announce(StatusText, "AI settings status: " + text);
    }

    // MARK: - Local snippets, quicklinks and clipboard history

    public void RefreshLauncherDisplay()
    {
        if (!_ready || _core is null)
        {
            return;
        }
        try
        {
            var prefs = _core.GetPersonalization();
            QuicklinksBox.Text = LauncherTextConfig.FormatQuicklinks(prefs.Quicklinks);
            SnippetsBox.Text = LauncherTextConfig.FormatSnippets(prefs.Snippets);
            ClipboardEnabledBox.IsChecked = prefs.ClipboardEnabled;
            ClipboardPausedBox.IsChecked = prefs.ClipboardPaused;
            ClipboardRetentionBox.Text = prefs.ClipboardRetentionDays.ToString();
            ClipboardExclusionsBox.Text = string.Join("\n", prefs.ClipboardExclusions);
            RefreshClipboardEntries();
        }
        catch (Exception)
        {
            SetLauncherStatus("Local launcher settings are unavailable.", error: true);
            SetClipboardStatus("Clipboard history is unavailable.", error: true);
        }
    }

    public void SaveLauncherSettings()
    {
        if (_core is null)
        {
            SetLauncherStatus("Local launcher settings are unavailable.", error: true);
            return;
        }
        var (quicklinks, quicklinkError) = LauncherTextConfig.ParseQuicklinks(QuicklinksBox.Text);
        if (quicklinkError is not null)
        {
            SetLauncherStatus(quicklinkError, error: true);
            return;
        }
        var (snippets, snippetError) = LauncherTextConfig.ParseSnippets(SnippetsBox.Text);
        if (snippetError is not null)
        {
            SetLauncherStatus(snippetError, error: true);
            return;
        }
        try
        {
            var prefs = _core.GetPersonalization();
            prefs.Quicklinks = quicklinks;
            prefs.Snippets = snippets;
            var saved = _core.SetPersonalization(prefs);
            QuicklinksBox.Text = LauncherTextConfig.FormatQuicklinks(saved.Quicklinks);
            SnippetsBox.Text = LauncherTextConfig.FormatSnippets(saved.Snippets);
            _onPersonalizationChanged?.Invoke();
            SetLauncherStatus("Saved local snippets and quicklinks.", error: false);
        }
        catch (Exception ex)
        {
            SetLauncherStatus(ex.Message, error: true);
        }
    }

    public void ApplyClipboardSettings()
    {
        if (_core is null)
        {
            SetClipboardStatus("Clipboard history is unavailable.", error: true);
            return;
        }
        if (!int.TryParse(ClipboardRetentionBox.Text.Trim(), out var retentionDays)
            || retentionDays < 1
            || retentionDays > 365)
        {
            SetClipboardStatus("Clipboard retention must be a whole number from 1 to 365 days.", error: true);
            return;
        }
        var exclusions = new List<string>();
        foreach (var rawLine in ClipboardExclusionsBox.Text.Split('\n'))
        {
            var item = rawLine.Trim();
            if (item.Length == 0)
            {
                continue;
            }
            if (item.Length > 256 || item.Any(char.IsControl))
            {
                SetClipboardStatus("Clipboard exclusion is too long or contains control characters.", error: true);
                return;
            }
            if (!exclusions.Any(existing => existing.Equals(item, StringComparison.OrdinalIgnoreCase)))
            {
                exclusions.Add(item);
            }
        }
        try
        {
            var prefs = _core.GetPersonalization();
            prefs.ClipboardEnabled = ClipboardEnabledBox.IsChecked == true;
            prefs.ClipboardPaused = ClipboardPausedBox.IsChecked == true;
            prefs.ClipboardRetentionDays = retentionDays;
            prefs.ClipboardExclusions = exclusions;
            var saved = _core.SetPersonalization(prefs);
            ClipboardEnabledBox.IsChecked = saved.ClipboardEnabled;
            ClipboardPausedBox.IsChecked = saved.ClipboardPaused;
            ClipboardRetentionBox.Text = saved.ClipboardRetentionDays.ToString();
            ClipboardExclusionsBox.Text = string.Join("\n", saved.ClipboardExclusions);
            _onPersonalizationChanged?.Invoke();
            RefreshClipboardEntries();
            SetClipboardStatus("Clipboard settings saved locally.", error: false);
        }
        catch (Exception ex)
        {
            RefreshLauncherDisplay();
            SetClipboardStatus(ex.Message, error: true);
        }
    }

    public void CaptureClipboardNow()
    {
        if (_core is null)
        {
            SetClipboardStatus("Clipboard history is unavailable.", error: true);
            return;
        }
        var read = WindowsClipboard.TryReadCurrent();
        var text = read.Value;
        if (!read.Ok || string.IsNullOrEmpty(text))
        {
            SetClipboardStatus(read.Error ?? "Clipboard has no plain text", error: true);
            return;
        }
        var outcome = _core.ClipboardRecord(text, "manual");
        SetClipboardStatus(outcome.Message, error: !outcome.Recorded);
        if (outcome.Recorded)
        {
            RefreshClipboardEntries();
        }
    }

    public void ClearClipboardHistory()
    {
        if (_core is null)
        {
            SetClipboardStatus("Clipboard history is unavailable.", error: true);
            return;
        }
        var answer = MessageBox.Show(
            this,
            "Clear all saved clipboard history, including pinned entries? This cannot be undone.",
            "Clear Clipboard History",
            MessageBoxButton.YesNo,
            MessageBoxImage.Warning);
        if (answer != MessageBoxResult.Yes)
        {
            return;
        }
        try
        {
            var cleared = _core.ClipboardClear();
            RefreshClipboardEntries();
            SetClipboardStatus(
                cleared == 0 ? "Clipboard history was already empty." : "Cleared saved clipboard history.",
                error: false);
        }
        catch (Exception)
        {
            SetClipboardStatus("Could not clear clipboard history.", error: true);
        }
    }

    public void RefreshClipboardEntries()
    {
        if (!_ready || _core is null)
        {
            return;
        }
        Keyriven.Core.CoreClipboardList list;
        try
        {
            list = _core.ClipboardList(ClipboardSearchBox?.Text ?? string.Empty);
        }
        catch (Exception)
        {
            ClipboardEntriesPanel.Children.Clear();
            ClipboardEntriesPanel.Children.Add(new TextBlock
            {
                Text = "Clipboard history is unavailable.",
                Foreground = SystemColors.GrayTextBrush,
                Margin = new Thickness(2, 4, 2, 4),
            });
            ClipboardSummaryText.Text = string.Empty;
            return;
        }
        ClipboardSummaryText.Text =
            $"{list.Entries.Count} shown · {list.TotalBytes} bytes stored · cap {list.MaxEntries} entries / {list.MaxTotalBytes} bytes · retention {list.RetentionDays} days for unpinned";
        ClipboardEntriesPanel.Children.Clear();
        if (list.Entries.Count == 0)
        {
            ClipboardEntriesPanel.Children.Add(new TextBlock
            {
                Text = string.IsNullOrWhiteSpace(ClipboardSearchBox?.Text)
                    ? "No saved clipboard entries yet."
                    : "No matching clipboard entries.",
                Foreground = SystemColors.GrayTextBrush,
                Margin = new Thickness(2, 4, 2, 4),
            });
            return;
        }
        foreach (var entry in list.Entries)
        {
            var row = new Grid { Margin = new Thickness(2, 4, 2, 4) };
            row.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            row.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            var textStack = new StackPanel();
            var firstLine = entry.Text
                .Split(new[] { "\r\n", "\n", "\r" }, StringSplitOptions.None)
                .FirstOrDefault(line => !string.IsNullOrWhiteSpace(line)) ?? "Clipboard item";
            firstLine = firstLine.Trim();
            if (firstLine.Length > 64)
            {
                firstLine = firstLine[..64] + "…";
            }
            textStack.Children.Add(new TextBlock
            {
                Text = firstLine,
                FontWeight = FontWeights.SemiBold,
                TextTrimming = TextTrimming.CharacterEllipsis,
            });
            textStack.Children.Add(new TextBlock
            {
                Text = entry.Pinned ? "Pinned · kept until unpinned or cleared" : "Local clipboard · " + entry.Source,
                Foreground = SystemColors.GrayTextBrush,
                FontSize = 11,
                TextTrimming = TextTrimming.CharacterEllipsis,
            });
            Grid.SetColumn(textStack, 0);
            row.Children.Add(textStack);

            var buttons = new StackPanel { Orientation = Orientation.Horizontal };
            var entryId = entry.Id;
            var entryText = entry.Text;
            var copy = new Button { Content = "Copy", Padding = new Thickness(8, 3, 8, 3), Margin = new Thickness(4, 0, 0, 0) };
            AutomationProperties.SetName(copy, "Copy clipboard entry");
            copy.Click += (_, _) =>
            {
                try
                {
                    Clipboard.SetText(entryText);
                    SetClipboardStatus("Copied clipboard entry to the clipboard.", error: false);
                }
                catch (Exception)
                {
                    SetClipboardStatus("Could not copy clipboard entry.", error: true);
                }
            };
            buttons.Children.Add(copy);
            var pin = new Button
            {
                Content = entry.Pinned ? "Unpin" : "Pin",
                Padding = new Thickness(8, 3, 8, 3),
                Margin = new Thickness(4, 0, 0, 0),
            };
            AutomationProperties.SetName(pin, entry.Pinned ? "Unpin clipboard entry" : "Pin clipboard entry");
            pin.Click += (_, _) =>
            {
                try
                {
                    _core.ClipboardPin(entryId, !entry.Pinned);
                    RefreshClipboardEntries();
                    SetClipboardStatus(entry.Pinned ? "Unpinned clipboard entry." : "Pinned clipboard entry.", error: false);
                }
                catch (Exception ex)
                {
                    SetClipboardStatus(ex.Message, error: true);
                }
            };
            buttons.Children.Add(pin);
            var delete = new Button { Content = "Delete", Padding = new Thickness(8, 3, 8, 3), Margin = new Thickness(4, 0, 0, 0) };
            AutomationProperties.SetName(delete, "Delete clipboard entry");
            delete.Click += (_, _) =>
            {
                try
                {
                    _core.ClipboardDelete(entryId);
                    RefreshClipboardEntries();
                    SetClipboardStatus("Deleted clipboard entry.", error: false);
                }
                catch (Exception)
                {
                    SetClipboardStatus("Could not delete clipboard entry.", error: true);
                }
            };
            buttons.Children.Add(delete);
            Grid.SetColumn(buttons, 1);
            row.Children.Add(buttons);
            ClipboardEntriesPanel.Children.Add(row);
        }
    }

    private void SetLauncherStatus(string text, bool error)
    {
        LauncherStatusText.Text = text;
        LauncherStatusText.Foreground = error ? Brushes.Firebrick : SystemColors.GrayTextBrush;
        Announce(LauncherStatusText, "Launcher settings status: " + text);
    }

    private void SetClipboardStatus(string text, bool error)
    {
        ClipboardStatusText.Text = text;
        ClipboardStatusText.Foreground = error ? Brushes.Firebrick : SystemColors.GrayTextBrush;
        Announce(ClipboardStatusText, "Clipboard history status: " + text);
    }

    private static void Announce(UIElement element, string text)
    {
        AutomationProperties.SetName(element, text);
        var peer = UIElementAutomationPeer.FromElement(element)
            ?? UIElementAutomationPeer.CreatePeerForElement(element);
        peer?.RaiseAutomationEvent(AutomationEvents.LiveRegionChanged);
    }

    private void Save_Click(object sender, RoutedEventArgs e)
    {
        SaveSettings();
    }

    private void RemoveKey_Click(object sender, RoutedEventArgs e)
    {
        RemoveKey();
    }

    private void SaveLauncher_Click(object sender, RoutedEventArgs e)
    {
        SaveLauncherSettings();
    }

    private void SaveClipboard_Click(object sender, RoutedEventArgs e)
    {
        ApplyClipboardSettings();
    }

    private void CaptureClipboard_Click(object sender, RoutedEventArgs e)
    {
        CaptureClipboardNow();
    }

    private void ClipboardSearchBox_TextChanged(object sender, TextChangedEventArgs e)
    {
        if (!_ready)
        {
            return;
        }
        RefreshClipboardEntries();
    }

    private void ClearClipboard_Click(object sender, RoutedEventArgs e)
    {
        ClearClipboardHistory();
    }

    private void Close_Click(object sender, RoutedEventArgs e)
    {
        Close();
    }

    protected override void OnClosed(EventArgs e)
    {
        KeyBox.Clear();
        base.OnClosed(e);
    }
}
