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

    // 分类：6 类，按「视觉 → 布局 → 分组 → 交互 → 扩展 → 关于」排列。
    // 其中「外观」「交互」「关于」各由两个面板拼接（见 SettingsWindow.ShowCategory）：
    // 透明度并入外观（同属视觉），快捷键并入交互（同属操作习惯），缓存与性能并入关于（低频只读）。
    private static IReadOnlyList<SettingsCategory> CreateCategories() =>
    [
        new(
            "appearance",
            "外观与主题",
            "皮肤、强调色与透明材质",
            [
                "theme", "themeProfile", "themeColors", "customThemes",
                "opacity", "transparencyMode", "layeredOpacity", "wholeWindowOpacity",
            ]),
        new(
            "layout",
            "布局与项目",
            "排列方式、尺寸与信息密度",
            [
                "layoutMode", "iconSize", "cardWidth", "cardHeight", "cardSize", "textSize",
                "itemSpacing", "rowSpacing", "contentPadding", "showShortcutBadge",
                "showFullItemName", "showItemTitle",
            ]),
        new(
            "groups",
            "分组标签",
            "位置、切换方式与标签尺寸",
            ["groupLayout", "groupSwitchMode", "groupLabelSize", "groupLabelFontSize", "groupNavigationWidth"]),
        new(
            "interaction",
            "交互",
            "打开方式、动画与快捷键",
            ["animationMode", "openItemsOnSingleClick", "hotkey", "startWithWindows"]),
        new(
            "extensions",
            "扩展与 OCR",
            "本地离线取字组件",
            []),
        new(
            "about",
            "关于",
            "版本、缓存与开源信息",
            []),
    ];

    private void OnPropertyChanged([CallerMemberName] string? propertyName = null) =>
        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(propertyName));
}
