using System.ComponentModel;
using System.Runtime.CompilerServices;
using FlickD.Desktop.Models;

namespace FlickD.Desktop.Presentation;

public sealed class SettingsWindowViewModel : INotifyPropertyChanged
{
    private SettingsCategory _selectedCategory;

    public SettingsWindowViewModel(SettingsPreviewSession session)
    {
        Session = session ?? throw new ArgumentNullException(nameof(session));
        Categories = CreateCategories();
        _selectedCategory = Categories[0];
    }

    public SettingsPreviewSession Session { get; }

    public IReadOnlyList<SettingsCategory> Categories { get; }

    public SettingsCategory SelectedCategory
    {
        get => _selectedCategory;
        set
        {
            ArgumentNullException.ThrowIfNull(value);
            if (Equals(_selectedCategory, value)) return;
            _selectedCategory = value;
            OnPropertyChanged();
        }
    }

    public Settings Working => Session.Working;

    public bool HasChanges => Session.HasChanges;

    public bool IsLeftNavigationWidthEnabled =>
        string.Equals(Working.GroupLayout, SettingsOptionValues.GroupLeft, StringComparison.Ordinal);

    public double CurrentOpacity =>
        string.Equals(Working.TransparencyMode, SettingsOptionValues.TransparencyWholeWindow, StringComparison.Ordinal)
            ? Working.WholeWindowOpacity
            : Working.LayeredOpacity;

    public event PropertyChangedEventHandler? PropertyChanged;

    public void Update(Action<Settings> mutation)
    {
        ArgumentNullException.ThrowIfNull(mutation);
        Session.Update(mutation);
        NotifySettingsStateChanged();
    }

    public void UpdateContinuousSetting(string settingKey, double value)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(settingKey);
        Update(settings =>
        {
            switch (settingKey)
            {
                case "iconSize": settings.IconSize = value; break;
                case "cardWidth": settings.CardWidth = value; break;
                case "cardHeight": settings.CardHeight = value; break;
                case "textSize": settings.TextSize = value; break;
                case "itemSpacing": settings.ItemSpacing = value; break;
                case "rowSpacing": settings.RowSpacing = value; break;
                case "contentPadding": settings.ContentPadding = value; break;
                case "groupLabelSize": settings.GroupLabelSize = value; break;
                case "groupLabelFontSize": settings.GroupLabelFontSize = value; break;
                case "groupNavigationWidth": settings.GroupNavigationWidth = value; break;
                case "groupHoverDelayMs": settings.GroupHoverDelayMs = (int)Math.Round(value); break;
                default: throw new ArgumentOutOfRangeException(nameof(settingKey), settingKey, null);
            }
        });
    }

    public void UpdateCurrentOpacity(double opacity)
    {
        var normalized = Math.Clamp(opacity, 0.55, 1.0);
        Update(settings =>
        {
            if (string.Equals(
                    settings.TransparencyMode,
                    SettingsOptionValues.TransparencyWholeWindow,
                    StringComparison.Ordinal))
            {
                settings.WholeWindowOpacity = normalized;
            }
            else
            {
                settings.LayeredOpacity = normalized;
            }

            settings.Opacity = normalized;
        });
    }

    public Settings Apply() => Working.Clone();

    public Settings Cancel()
    {
        var restored = Session.Cancel();
        NotifySettingsStateChanged();
        return restored;
    }

    public void ResetCurrentOpacity()
    {
        Update(settings =>
        {
            if (string.Equals(
                    settings.TransparencyMode,
                    SettingsOptionValues.TransparencyWholeWindow,
                    StringComparison.Ordinal))
            {
                settings.WholeWindowOpacity = 0.85;
            }
            else
            {
                settings.LayeredOpacity = 0.85;
            }

            settings.Opacity = 0.85;
        });
    }

    private void NotifySettingsStateChanged()
    {
        OnPropertyChanged(nameof(Working));
        OnPropertyChanged(nameof(HasChanges));
        OnPropertyChanged(nameof(IsLeftNavigationWidthEnabled));
        OnPropertyChanged(nameof(CurrentOpacity));
    }

    // 从实际尺寸推断预设，避免额外保存可能与尺寸冲突的状态。
    private sealed record Density(double Icon, double Width, double Height, double Font, double ColumnGap, double RowGap, double Padding)
    {
        public static Density From(Settings s) =>
            new(s.IconSize, s.CardWidth, s.CardHeight, s.TextSize, s.ItemSpacing, s.RowSpacing, s.ContentPadding);

        public void Apply(Settings s)
        {
            s.IconSize = Icon;
            s.CardWidth = Width;
            s.CardHeight = Height;
            s.TextSize = Font;
            s.ItemSpacing = ColumnGap;
            s.RowSpacing = RowGap;
            s.ContentPadding = Padding;
        }
    }

    private static readonly Dictionary<string, Density> Densities = new()
    {
        ["compact"] = new(36, 92, 82, 12, 4, 4, 10),
        ["standard"] = Density.From(new Settings()),
        ["spacious"] = new(52, 128, 112, 14, 12, 12, 22),
    };

    public string CurrentDensity
    {
        get
        {
            var current = Density.From(Working);
            foreach (var pair in Densities)
                if (pair.Value == current) return pair.Key;
            return "custom";
        }
    }

    public void ApplyDensity(string preset) => Update(Densities[preset].Apply);

    private static IReadOnlyList<SettingsCategory> CreateCategories() =>
    [
        new("general", "常规", "启动与快速访问", ["startWithWindows"]),
        new(
            "appearance",
            "外观",
            "皮肤、材质与动画",
            [
                "followSystemTheme", "themeProfileId", "animationMode", "groupTransitionAnimation",
                "theme", "themeProfile", "themeColors", "customThemes",
                "opacity", "transparencyMode", "layeredOpacity", "wholeWindowOpacity",
            ]),
        new(
            "layout",
            "布局与分组",
            "排列、密度与分组导航",
            [
                "layoutMode", "iconSize", "cardWidth", "cardHeight", "cardSize", "textSize",
                "itemSpacing", "rowSpacing", "contentPadding", "showShortcutBadge",
                "showFullItemName", "showItemTitle",
                "groupLayout", "groupLabelSize", "groupLabelFontSize", "groupNavigationWidth",
            ]),
        new(
            "interaction",
            "操作与快捷键",
            "打开、切换与全局快捷键",
            ["groupSwitchMode", "groupHoverDelayMs", "openItemsOnSingleClick", "hotkey", "screenshotHotkey"]),
        new("capture", "截图与取字", "截图标注与离线文字识别", ["ocrEnabled", "ocrShowResultWindow"]),
        new("data", "数据与维护", "备份、配置位置与缓存", []),
        new(
            "about",
            "关于",
            "版本、更新与开源信息",
            []),
    ];

    private void OnPropertyChanged([CallerMemberName] string? propertyName = null) =>
        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(propertyName));
}
