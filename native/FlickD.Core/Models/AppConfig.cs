using System.Collections.ObjectModel;
using System.ComponentModel;
using System.Text.Json.Serialization;
using FlickD.Core.Models;

namespace FlickD.Desktop.Models;

public sealed class AppConfig
{
    // 配置结构版本：缺失字段按版本 0（旧格式）处理；当前版本为 1。
    // 版本 1 仅新增顶层字段，不重排、不删改用户已有数据。
    public const int CurrentVersion = 1;

    [JsonPropertyName("configVersion")]
    public int ConfigVersion { get; set; }

    [JsonPropertyName("groups")]
    public ObservableCollection<Group> Groups { get; set; } = [];

    [JsonPropertyName("settings")]
    public Settings Settings { get; set; } = new();
}

public sealed class Group
{
    [JsonPropertyName("id")]
    public string Id { get; set; } = Guid.NewGuid().ToString("N");

    [JsonPropertyName("name")]
    public string Name { get; set; } = "未命名分组";

    [JsonPropertyName("collapsed")]
    public bool Collapsed { get; set; }

    [JsonPropertyName("items")]
    public ObservableCollection<LauncherItem> Items { get; set; } = [];

    [JsonPropertyName("sortMode")]
    public string SortMode { get; set; } = "custom";
}

public sealed class LauncherItem : INotifyPropertyChanged
{
    private object? _iconImage;
    private int _iconRequestVersion;
    [JsonPropertyName("id")]
    public string Id { get; set; } = Guid.NewGuid().ToString("N");

    [JsonPropertyName("name")]
    public string Name { get; set; } = "未命名项目";

    [JsonPropertyName("path")]
    public string Path { get; set; } = string.Empty;

    [JsonPropertyName("icon")]
    public string? Icon { get; set; }

    [JsonPropertyName("command")]
    public string Command { get; set; } = string.Empty;

    [JsonPropertyName("kind")]
    public string Kind { get; set; } = "app";

    [JsonPropertyName("hotkey")]
    public string Hotkey { get; set; } = string.Empty;

    [JsonPropertyName("isEnabled")]
    public bool IsEnabled { get; set; } = true;

    [JsonPropertyName("useCount")]
    public long UseCount { get; set; }

    [JsonPropertyName("lastUsedUtc")]
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public DateTimeOffset? LastUsedUtc { get; set; }

    [JsonPropertyName("aliases")]
    public string Aliases { get; set; } = string.Empty;

    // 空名字兜底：历史数据或异常路径解析出的空 Name 不能让条目在界面上变成「无字图标」。
    [JsonIgnore]
    public string DisplayName
    {
        get
        {
            var name = string.IsNullOrWhiteSpace(Name) ? "未命名项目" : Name;
            var display = name.EndsWith(".lnk", StringComparison.OrdinalIgnoreCase)
                ? name[..^4]
                : name.EndsWith(".desktop", StringComparison.OrdinalIgnoreCase) ? name[..^8] : name;
            return string.IsNullOrWhiteSpace(display) ? "未命名项目" : display;
        }
    }

    [JsonIgnore]
    public bool IsCommand => Kind == "command";

    // 仅搜索态展示用：搜索结果显示所属分组名；非搜索态为 null。不参与序列化与合并。
    [JsonIgnore]
    public string? SearchGroupName { get; set; }

    // 平台无关的图标承载：Desktop 塞 System.Windows.Media.ImageSource，Linux 塞 Avalonia.Media.IImage。
    [JsonIgnore]
    public object? IconImage
    {
        get => _iconImage;
        set
        {
            if (ReferenceEquals(_iconImage, value)) return;
            _iconImage = value;
            PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(IconImage)));
        }
    }

    [JsonIgnore]
    public int IconRequestVersion
    {
        get => _iconRequestVersion;
        set => _iconRequestVersion = value;
    }

    public event PropertyChangedEventHandler? PropertyChanged;
}

public sealed class Settings
{
    [JsonPropertyName("hotkey")]
    public string Hotkey { get; set; } = "Alt+Space";

    [JsonPropertyName("screenshotHotkey")]
    public string ScreenshotHotkey { get; set; } = "Ctrl+Shift+A";

    [JsonPropertyName("theme")]
    public string Theme { get; set; } = "dark";

    [JsonPropertyName("themeProfile")]
    public string ThemeProfile { get; set; } = "深色";

    [JsonPropertyName("themeColors")]
    public ThemeColors ThemeColors { get; set; } = ThemeColors.Dark();

    [JsonPropertyName("customThemes")]
    public List<ThemeProfile> CustomThemes { get; set; } = [];

    // 当前皮肤标识：内置皮肤用 ThemePresets 固定 Id，自定义皮肤用其名称。
    // 默认为空，由 ConfigStore.Normalize 在加载/保存前按旧字段推断，避免"默认值"被误认为用户选择。
    [JsonPropertyName("themeProfileId")]
    public string ThemeProfileId { get; set; } = "";

    // 跟随 Windows 深浅色：开启后在浅色/深色内置皮肤间自动切换。
    [JsonPropertyName("followSystemTheme")]
    public bool FollowSystemTheme { get; set; }

    [JsonPropertyName("opacity")]
    public double Opacity { get; set; } = 1.0;

    [JsonPropertyName("layoutMode")]
    public string LayoutMode { get; set; } = "tile";

    [JsonPropertyName("iconSize")]
    public double IconSize { get; set; } = 44;

    [JsonPropertyName("cardWidth")]
    public double CardWidth { get; set; } = 108;

    [JsonPropertyName("cardHeight")]
    public double CardHeight { get; set; } = 96;

    [JsonPropertyName("cardSize")]
    public double CardSize { get; set; } = 108;

    [JsonPropertyName("textSize")]
    public double TextSize { get; set; } = 12;

    [JsonPropertyName("itemSpacing")]
    public double ItemSpacing { get; set; } = 8;

    [JsonPropertyName("rowSpacing")]
    public double RowSpacing { get; set; } = 8;

    [JsonPropertyName("contentPadding")]
    public double ContentPadding { get; set; } = 16;

    [JsonPropertyName("showShortcutBadge")]
    public bool ShowShortcutBadge { get; set; }

    [JsonPropertyName("showFullItemName")]
    public bool ShowFullItemName { get; set; }

    [JsonPropertyName("showItemTitle")]
    public bool ShowItemTitle { get; set; } = true;

    [JsonPropertyName("groupLayout")]
    public string GroupLayout { get; set; } = SettingsOptionValues.GroupLeft;

    [JsonPropertyName("groupSwitchMode")]
    public string GroupSwitchMode { get; set; } = SettingsOptionValues.GroupSwitchClick;

    [JsonPropertyName("groupLabelSize")]
    public double GroupLabelSize { get; set; } = 36;

    [JsonPropertyName("groupLabelFontSize")]
    public double GroupLabelFontSize { get; set; } = 13;

    [JsonPropertyName("groupNavigationWidth")]
    public double GroupNavigationWidth { get; set; } = 132;

    [JsonPropertyName("transparencyMode")]
    public string? TransparencyMode { get; set; }

    [JsonPropertyName("layeredOpacity")]
    public double LayeredOpacity { get; set; } = 0.85;

    [JsonPropertyName("wholeWindowOpacity")]
    public double WholeWindowOpacity { get; set; } = 0.85;

    [JsonPropertyName("animationMode")]
    public string AnimationMode { get; set; } = SettingsOptionValues.AnimationSystem;

    // 分组切换时的内容过渡动画（透明度/位移）。默认关闭，避免切换时图标跳动。
    [JsonPropertyName("groupTransitionAnimation")]
    public bool GroupTransitionAnimation { get; set; }

    [JsonPropertyName("startWithWindows")]
    public bool StartWithWindows { get; set; }

    [JsonPropertyName("openItemsOnSingleClick")]
    public bool OpenItemsOnSingleClick { get; set; } = true;

    [JsonPropertyName("groupHoverDelayMs")]
    public int GroupHoverDelayMs { get; set; } = SettingsOptionValues.DefaultGroupHoverDelayMs;

    // 上次停留的分组；缺失或找不到时回退到第一个非空分组。非用户主动编辑字段。
    [JsonPropertyName("lastGroupId")]
    public string? LastGroupId { get; set; }

    // 本地离线取字（OCR）总开关。默认关闭：启动时不加载组件、不检查任何 OCR 资源。
    [JsonPropertyName("ocrEnabled")]
    public bool OcrEnabled { get; set; }

    // 取字结果呈现方式：false=直接写剪贴板并提示；true=弹出可编辑结果窗。默认快速模式。
    [JsonPropertyName("ocrShowResultWindow")]
    public bool OcrShowResultWindow { get; set; }

    // 字段清单不再手工维护：SettingsPipeline 反射复制全部可写属性，
    // 新增设置字段自动纳入，避免设置预览/保存链路漏复制。
    public Settings Clone() => SettingsPipeline.Clone(this);
}

public sealed class ThemeProfile
{
    // 皮肤标识：内置皮肤为 ThemePresets 固定 Id；自定义皮肤留空，以 Name 作为标识。
    [JsonPropertyName("id")]
    public string? Id { get; set; }

    [JsonPropertyName("name")]
    public string Name { get; set; } = "自定义风格";

    [JsonPropertyName("colors")]
    public ThemeColors Colors { get; set; } = ThemeColors.Dark();

    // 材质档：opaque / layered / acrylic / wholeWindow（null 视为 opaque，兼容旧配置）。
    [JsonPropertyName("material")]
    public string? Material { get; set; }

    // 材质浓度；null 时由 SkinApplier 按材质取默认值。
    [JsonPropertyName("opacity")]
    public double? Opacity { get; set; }
}

public sealed class ThemeColors
{
    [JsonPropertyName("panel")] public string Panel { get; set; } = "#111216";
    [JsonPropertyName("panelBorder")] public string PanelBorder { get; set; } = "#10FFFFFF";
    [JsonPropertyName("surface")] public string Surface { get; set; } = "#17191F";
    [JsonPropertyName("surfaceBorder")] public string SurfaceBorder { get; set; } = "#12FFFFFF";
    [JsonPropertyName("footer")] public string Footer { get; set; } = "#0B0C0F";
    [JsonPropertyName("textPrimary")] public string TextPrimary { get; set; } = "#F4F4F6";
    [JsonPropertyName("textSecondary")] public string TextSecondary { get; set; } = "#A8ACB8";
    [JsonPropertyName("accent")] public string Accent { get; set; } = "#8B5CF6";
    [JsonPropertyName("hover")] public string Hover { get; set; } = "#1E212A";
    [JsonPropertyName("iconSurface")] public string IconSurface { get; set; } = "#1C1E26";

    // 语义扩展层：默认留空，由 ThemeResourceUpdater 从基础色派生，兼容缺少这些字段的旧配置。
    [JsonPropertyName("card")] public string Card { get; set; } = "";
    [JsonPropertyName("well")] public string Well { get; set; } = "";
    [JsonPropertyName("elevated")] public string Elevated { get; set; } = "";
    [JsonPropertyName("cardBorder")] public string CardBorder { get; set; } = "";
    [JsonPropertyName("hairline")] public string Hairline { get; set; } = "";
    [JsonPropertyName("textTertiary")] public string TextTertiary { get; set; } = "";
    [JsonPropertyName("textDisabled")] public string TextDisabled { get; set; } = "";
    [JsonPropertyName("shadow")] public string Shadow { get; set; } = "";
    [JsonPropertyName("sheen")] public string Sheen { get; set; } = "";

    public static ThemeColors Dark() => new()
    {
        Card = "#17191F", Well = "#0B0C0F", Elevated = "#1C1E26", CardBorder = "#12FFFFFF",
        Hairline = "#10FFFFFF", TextTertiary = "#787D8C", TextDisabled = "#4E5361",
        Shadow = "#75000000", Sheen = "#0FFFFFFF",
    };

    public static ThemeColors Light() => new()
    {
        Panel = "#FAFAFA", PanelBorder = "#1218181B", Surface = "#FFFFFF", SurfaceBorder = "#1318181B",
        Footer = "#F2F3F5", TextPrimary = "#18181B", TextSecondary = "#52525B", Accent = "#7C3AED",
        Hover = "#F4F4F5", IconSurface = "#F2F3F5",
        Card = "#FFFFFF", Well = "#F2F3F5", Elevated = "#FFFFFF", CardBorder = "#1318181B",
        Hairline = "#1218181B", TextTertiary = "#71717A", TextDisabled = "#A1A1AA",
        Shadow = "#1A18181B", Sheen = "#0AFFFFFF",
    };

    public ThemeColors Clone() => new()
    {
        Panel = Panel, PanelBorder = PanelBorder, Surface = Surface, SurfaceBorder = SurfaceBorder,
        Footer = Footer, TextPrimary = TextPrimary, TextSecondary = TextSecondary,
        Accent = Accent, Hover = Hover, IconSurface = IconSurface,
        Card = Card, Well = Well, Elevated = Elevated, CardBorder = CardBorder,
        Hairline = Hairline, TextTertiary = TextTertiary, TextDisabled = TextDisabled,
        Shadow = Shadow, Sheen = Sheen,
    };
}
