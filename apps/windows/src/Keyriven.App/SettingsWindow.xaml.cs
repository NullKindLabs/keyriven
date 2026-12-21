using System.Windows;
using System.Windows.Automation;
using System.Windows.Automation.Peers;
using System.Windows.Media;
using Keyriven.Core;

namespace Keyriven.App;

/// <summary>
/// Accessible native settings for the optional BYOK AI endpoint/model and
/// secure key storage. The key is only written to Windows Credential Manager
/// (or supplied via environment) and is never shown again or written to disk.
/// </summary>
public partial class SettingsWindow : Window
{
    private readonly AiSettingsStore _settingsStore;
    private readonly IAiSecretStore _secretStore;
    private readonly Func<string, string?> _environment;

    public SettingsWindow()
        : this(new AiSettingsStore(), new AiCredentialStore(), AiRuntimeEnvironment.Lookup)
    {
    }

    public SettingsWindow(
        AiSettingsStore settingsStore,
        IAiSecretStore secretStore,
        Func<string, string?>? environment = null)
    {
        InitializeComponent();
        _settingsStore = settingsStore;
        _secretStore = secretStore;
        _environment = environment ?? AiRuntimeEnvironment.Lookup;
        RefreshDisplay();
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
        var peer = UIElementAutomationPeer.FromElement(StatusText)
            ?? UIElementAutomationPeer.CreatePeerForElement(StatusText);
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
