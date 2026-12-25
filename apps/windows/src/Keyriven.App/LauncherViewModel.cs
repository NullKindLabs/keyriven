using System.ComponentModel;
using System.Runtime.CompilerServices;
using System.Windows;
using System.Windows.Media;
using Keyriven.Core;

namespace Keyriven.App;

/// <summary>Immutable presentation row. Text, action and ordering come from Rust.</summary>
public sealed class ResultRow
{
    public bool IsEmpty { get; init; }
    public bool Actionable { get; init; }
    public string Title { get; init; } = string.Empty;
    public string Subtitle { get; init; } = string.Empty;
    public string Glyph { get; init; } = string.Empty;
    public ImageSource? Icon { get; init; }
    public CoreResult? Result { get; init; }

    public Visibility ContentVisibility => IsEmpty ? Visibility.Hidden : Visibility.Visible;
    public Visibility IconVisibility => !IsEmpty && Icon is not null ? Visibility.Visible : Visibility.Collapsed;
    public Visibility IconFallbackVisibility =>
        !IsEmpty && Icon is null && !string.IsNullOrEmpty(Glyph) ? Visibility.Visible : Visibility.Collapsed;

    public string AccessibilityLabel => IsEmpty
        ? "Empty result slot"
        : string.IsNullOrWhiteSpace(Subtitle) ? Title : $"{Title}, {Subtitle}";
}

/// <summary>
/// Presentation state for the six fixed result slots. It asks the shared Rust
/// core for every search and only translates the returned rows into WPF state.
/// </summary>
public sealed class LauncherViewModel : INotifyPropertyChanged
{
    public const int RowCount = 6;

    private readonly KeyrivenCoreBridge _core;
    private List<CoreResult> _results = new();
    private int _selectedIndex = -1;
    private IReadOnlyList<ResultRow> _rows;
    private string _footerHint = "Esc Close";
    private string _shortcutLabel = "…";
    private string _shortcutAccessibilityLabel = "Global shortcut unavailable";
    private CorePersonalization _personalization = new();

    public LauncherViewModel(KeyrivenCoreBridge core)
    {
        _core = core;
        _rows = EmptyRows();
        ReloadPersonalization();
    }

    public void ReloadPersonalization()
    {
        try
        {
            _personalization = _core.GetPersonalization();
        }
        catch (Exception)
        {
            // Keep the last known local preferences; search still works.
        }
    }

    public CorePersonalization Personalization => _personalization;

    public bool IsFavorite(CoreResult result)
    {
        var kind = FavoriteKind(result);
        var key = FavoriteKey(result);
        if (kind is null || key is null)
        {
            return false;
        }
        return _personalization.Favorites.Any(fav => fav.Kind == kind && fav.Key == key);
    }

    public bool ToggleFavorite(CoreResult result, out string message)
    {
        var kind = FavoriteKind(result);
        var key = FavoriteKey(result);
        if (kind is null || key is null)
        {
            message = "This result cannot be favorited";
            return false;
        }
        try
        {
            var outcome = _core.ToggleFavorite(kind, key);
            _personalization = outcome.Personalization;
            message = outcome.Favorite ? "Added to Favorites" : "Removed from Favorites";
            return outcome.Favorite;
        }
        catch (Exception ex)
        {
            message = ex.Message;
            return false;
        }
    }

    public static string? FavoriteKind(CoreResult result) => result.Kind switch
    {
        "app" => "app",
        "quicklink" => "quicklink",
        "snippet" => "snippet",
        _ => null,
    };

    public static string? FavoriteKey(CoreResult result)
    {
        if (result.Kind is "app" or "quicklink")
        {
            return string.IsNullOrEmpty(result.Value) ? null : result.Value;
        }
        if (result.Kind == "snippet" && result.Id.StartsWith("snippet:", StringComparison.Ordinal))
        {
            return result.Id["snippet:".Length..];
        }
        return null;
    }

    public event PropertyChangedEventHandler? PropertyChanged;

    public event Action<string>? AnnounceRequested;

    public IReadOnlyList<ResultRow> Rows
    {
        get => _rows;
        private set
        {
            _rows = value;
            OnPropertyChanged();
        }
    }

    public int SelectedIndex
    {
        get => _selectedIndex;
        private set => SetSelected(value, announce: false);
    }

    public string FooterHint
    {
        get => _footerHint;
        private set
        {
            if (_footerHint == value)
            {
                return;
            }
            _footerHint = value;
            OnPropertyChanged();
        }
    }

    public string ShortcutLabel
    {
        get => _shortcutLabel;
        private set
        {
            if (_shortcutLabel == value)
            {
                return;
            }
            _shortcutLabel = value;
            OnPropertyChanged();
        }
    }

    public string ShortcutAccessibilityLabel
    {
        get => _shortcutAccessibilityLabel;
        private set
        {
            if (_shortcutAccessibilityLabel == value)
            {
                return;
            }
            _shortcutAccessibilityLabel = value;
            OnPropertyChanged();
        }
    }

    public CoreResult? SelectedResult =>
        _selectedIndex >= 0 && _selectedIndex < _results.Count ? _results[_selectedIndex] : null;

    public void SetShortcut(HotkeyBinding? binding)
    {
        if (binding is null)
        {
            ShortcutLabel = "No shortcut";
            ShortcutAccessibilityLabel = "No global shortcut available; open Keyriven from the notification area";
        }
        else
        {
            ShortcutLabel = binding.DisplayName;
            ShortcutAccessibilityLabel = $"Global shortcut {binding.DisplayName}";
        }
    }

    public void SetFooterHint(string hint) => FooterHint = hint;

    public void RefreshFooter() => UpdateFooter();

    public CoreSearchResponse? Refresh(
        string query,
        bool filesReady,
        bool useIndexedFiles,
        string? preserveSelectionId = null,
        string date = "")
    {
        try
        {
            var response = _core.Search(
                query,
                files: Array.Empty<CoreFile>(),
                filesReady: filesReady,
                useIndexedFiles: useIndexedFiles,
                maxResults: RowCount,
                date: date);
            ApplyResponse(response, preserveSelectionId);
            return response;
        }
        catch (Exception)
        {
            ApplyFailure("The shared Keyriven core is unavailable.");
            return null;
        }
    }

    public void Clear()
    {
        _results = new List<CoreResult>();
        _selectedIndex = -1;
        Rows = EmptyRows();
        OnPropertyChanged(nameof(SelectedIndex));
        FooterHint = "Esc Close";
    }

    public void ShowAiPending()
    {
        ApplyLocalRows(new CoreResult
        {
            Id = "ai:pending",
            Kind = "hint",
            Title = "Asking AI provider…",
            Subtitle = "Waiting for your configured provider",
            Action = "none",
            Value = string.Empty,
            IconRef = string.Empty,
            Actionable = false,
        });
    }

    public void ShowAiAnswer(string answer)
    {
        ApplyLocalRows(new CoreResult
        {
            Id = "ai:answer",
            Kind = "ai",
            Title = "AI answer",
            Subtitle = DisplaySnippet(answer),
            Action = "copy",
            Value = answer,
            IconRef = "symbol:questionmark",
            Actionable = true,
        });
    }

    public void ShowAiFailure(string message)
    {
        ApplyLocalRows(new CoreResult
        {
            Id = "ai:error",
            Kind = "hint",
            Title = "AI request failed",
            Subtitle = message,
            Action = "none",
            Value = string.Empty,
            IconRef = string.Empty,
            Actionable = false,
        });
    }

    private void ApplyLocalRows(params CoreResult[] rows)
    {
        _results = rows.ToList();
        var target = _results.FindIndex(row => row.Actionable);
        _selectedIndex = target >= 0 ? target : 0;
        Rows = BuildRows(_results);
        OnPropertyChanged(nameof(SelectedIndex));
        UpdateFooter();
    }

    private static string DisplaySnippet(string text)
    {
        var collapsed = string.Join(" ", text.Split((char[]?)null, StringSplitOptions.RemoveEmptyEntries));
        const int limit = 280;
        if (collapsed.Length <= limit)
        {
            return collapsed;
        }
        return collapsed[..limit] + "…";
    }

    public void MoveSelection(int delta)
    {
        var actionable = new List<int>();
        for (var index = 0; index < _results.Count; index++)
        {
            if (_results[index].Actionable)
            {
                actionable.Add(index);
            }
        }
        if (actionable.Count == 0)
        {
            return;
        }

        var currentPosition = actionable.IndexOf(_selectedIndex);
        if (currentPosition < 0)
        {
            currentPosition = 0;
        }
        var nextPosition = delta switch
        {
            1 => (currentPosition + 1) % actionable.Count,
            -1 => (currentPosition - 1 + actionable.Count) % actionable.Count,
            _ => Math.Clamp(currentPosition + delta, 0, actionable.Count - 1),
        };
        SetSelected(actionable[nextPosition], announce: true);
    }

    /// <summary>Select an actionable row on click without stealing focus.</summary>
    public bool SelectResult(CoreResult result)
    {
        var index = _results.FindIndex(row => row.Actionable && row.Id == result.Id);
        if (index < 0)
        {
            return false;
        }
        SetSelected(index, announce: false);
        return true;
    }

    public void RecordUse(CoreResult result)
    {
        _core.RecordUse(result);
    }

    private void SetSelected(int index, bool announce)
    {
        if (index < 0 || index >= _results.Count || !_results[index].Actionable)
        {
            return;
        }
        if (_selectedIndex == index)
        {
            return;
        }
        _selectedIndex = index;
        OnPropertyChanged(nameof(SelectedIndex));
        UpdateFooter();
        if (announce)
        {
            AnnounceSelection();
        }
    }

    private void ApplyResponse(CoreSearchResponse response, string? preserveSelectionId)
    {
        if (response.IsError)
        {
            ApplyFailure(response.Error ?? "Search failed.");
            return;
        }

        _results = response.Results.Take(RowCount).ToList();
        var target = -1;
        if (!string.IsNullOrEmpty(preserveSelectionId))
        {
            target = _results.FindIndex(row => row.Actionable && row.Id == preserveSelectionId);
        }
        if (target < 0)
        {
            target = _results.FindIndex(row => row.Actionable);
        }
        if (target < 0 && _results.Count > 0)
        {
            target = 0;
        }
        _selectedIndex = target;

        // Replace rows first, then re-raise SelectedIndex: WPF clears the
        // ListBox selection whenever ItemsSource is replaced.
        Rows = BuildRows(_results);
        OnPropertyChanged(nameof(SelectedIndex));
        UpdateFooter();
    }

    private void ApplyFailure(string message)
    {
        _results = new List<CoreResult>
        {
            new CoreResult
            {
                Id = "hint:core-error",
                Kind = "hint",
                Title = "Keyriven core error",
                Subtitle = message,
                Action = "none",
                Value = string.Empty,
                IconRef = string.Empty,
                Actionable = false,
            },
        };
        _selectedIndex = 0;
        Rows = BuildRows(_results);
        OnPropertyChanged(nameof(SelectedIndex));
        UpdateFooter();
    }

    private static List<ResultRow> BuildRows(IReadOnlyList<CoreResult> results)
    {
        var rows = new List<ResultRow>(RowCount);
        for (var index = 0; index < RowCount; index++)
        {
            if (index >= results.Count)
            {
                rows.Add(new ResultRow { IsEmpty = true });
                continue;
            }
            var result = results[index];
            var glyph = result.Kind switch
            {
                "calculator" => "=",
                "ai" => "?",
                "snippet" => "!",
                "quicklink" => "↗",
                "clipboard" => "≡",
                "command" => ">",
                "window" => "▢",
                "hint" => "i",
                _ => string.Empty,
            };
            rows.Add(new ResultRow
            {
                Result = result,
                IsEmpty = false,
                Actionable = result.Actionable,
                Title = result.Title,
                Subtitle = result.Subtitle,
                Glyph = glyph,
                Icon = IconProvider.Shared.GetIcon(result),
            });
        }
        return rows;
    }

    private static List<ResultRow> EmptyRows()
    {
        var rows = new List<ResultRow>(RowCount);
        for (var index = 0; index < RowCount; index++)
        {
            rows.Add(new ResultRow { IsEmpty = true });
        }
        return rows;
    }

    private void UpdateFooter()
    {
        var parts = new List<string>();
        var actionableCount = _results.Count(row => row.Actionable);
        if (actionableCount > 1)
        {
            parts.Add("↑↓ Navigate");
        }
        var current = SelectedResult;
        if (current is { Actionable: true })
        {
            var actionHint = current.Action switch
            {
                "launch_app" => "Enter Open app",
                "open_file" => "Enter Open file",
                "ask_ai" => "Enter Ask AI",
                "open_url" => "Enter Open link",
                "open_command" => "Enter Open command",
                "focus_window" => "Enter Focus window",
                "copy" => "Enter Copy result",
                _ => string.Empty,
            };
            if (!string.IsNullOrEmpty(actionHint))
            {
                parts.Add(actionHint);
            }
            if (current.Kind == "window" || KeyrivenCoreBridge.ContextActions(current, IsFavorite(current)).Count > 0)
            {
                parts.Add("Tab Actions");
            }
        }
        parts.Add("Esc Close");
        FooterHint = string.Join("   ", parts);
    }

    private void AnnounceSelection()
    {
        var current = SelectedResult;
        if (current is null)
        {
            return;
        }
        var label = string.IsNullOrWhiteSpace(current.Subtitle)
            ? current.Title
            : $"{current.Title}, {current.Subtitle}";
        AnnounceRequested?.Invoke(label);
    }

    private void OnPropertyChanged([CallerMemberName] string? propertyName = null)
    {
        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(propertyName));
    }
}
