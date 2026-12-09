namespace FlickD.Desktop.Models;

// 内置皮肤预设：两深两浅，配色与材质档成对定义。固定 Id 供配置引用（Settings.ThemeProfileId）；
// 自定义皮肤（CustomThemes）Id 留空、以 Name 为标识。
//
// 配色方法论（四个预设共用一套规则，所以它们看起来像同一个 App 的四个皮肤，而不是四套设计）：
//   1. 层级靠「明度四阶」而不是描边：Panel → Card → Elevated → Hover，每阶只差 6–12 级灰。
//      深色每阶更亮，浅色每阶更暗——浅色主题里 hover 变暗比变亮更自然。
//   2. 只有强调色带彩度，其余全部是中性灰。强调色只出现在焦点、选中、进度这类功能性位置。
//   3. 深色用「近黑不纯黑」(#0B0C0E 一类)，纯黑在 OLED 上和窗口阴影糊成一片；
//      浅色用「暖白不纯白」(#F6F5F1 一类)，纯白在暗环境里刺眼。
//   4. 描边一律半透明白/黑（#14FFFFFF / #141B1A16），这样同一套色值在玻璃材质下也不会脏。
//
// Id 保持不变（fluent-light / fluent-dark / contrast / glass）是为了让老配置零迁移：
// ConfigStore 认不出 Id 时会退回默认皮肤，会丢掉用户当前选的是哪一个。
public static class ThemePresets
{
    // 「石墨」：中性冷灰 + 薄荷青。默认深色。
    public const string GraphiteId = "fluent-dark";
    // 「深空」：蓝调深色 + 靛紫，玻璃材质。
    public const string DeepSpaceId = "glass";
    // 「纸白」：暖白纸感 + 深青。
    public const string PaperId = "fluent-light";
    // 「冷雾」：冷灰蓝 + 蓝，边框更清晰的一版浅色。
    public const string MistId = "contrast";

    public static ThemeProfile Graphite { get; } = new()
    {
        Id = GraphiteId,
        Name = "石墨",
        Material = "opaque",
        Opacity = 1.0,
        Colors = new ThemeColors
        {
            // 完全中性的冷灰，一点色偏都不带 —— 目的是让磁贴里那些花花绿绿的应用图标
            // 成为界面上唯一的颜色。强调色用薄荷青，在近黑底上比绿色更「电子」一点。
            Panel = "#0B0C0E", PanelBorder = "#14FFFFFF", Surface = "#131417", SurfaceBorder = "#12FFFFFF",
            Footer = "#08090A", TextPrimary = "#F1F2F4", TextSecondary = "#9EA2AA",
            Accent = "#2DD4BF", Hover = "#191B1F", IconSurface = "#191B1F",
            Card = "#131417", Well = "#08090A", Elevated = "#1D2025", CardBorder = "#00FFFFFF",
            Hairline = "#14FFFFFF", TextTertiary = "#73787F", TextDisabled = "#474B52",
            Shadow = "#80000000", Sheen = "#0AFFFFFF",
        },
    };

    public static ThemeProfile DeepSpace { get; } = new()
    {
        Id = DeepSpaceId,
        Name = "深空",
        Material = "acrylic",
        // 0.82 而不是更薄：启动器是叠在别人窗口上用的，太透会让磁贴文字压在亮背景上糊掉。
        // 这个浓度还能看出磨砂和壁纸色，但正文始终有底。
        Opacity = 0.82,
        Colors = new ThemeColors
        {
            // 带蓝调的深色，给玻璃材质留了余地：磨砂后面透出壁纸时，蓝调比中性灰更耐看。
            // 强调色靛紫 #818CF8 是深蓝底上少数几个既不脏又够亮的紫。
            Panel = "#0D111B", PanelBorder = "#2A3450", Surface = "#161C29", SurfaceBorder = "#26304A",
            Footer = "#090C14", TextPrimary = "#EDF1FA", TextSecondary = "#A6B0C6",
            Accent = "#818CF8", Hover = "#1C2436", IconSurface = "#1C2436",
            Card = "#131926", Well = "#080B12", Elevated = "#212B40", CardBorder = "#24FFFFFF",
            Hairline = "#1EFFFFFF", TextTertiary = "#7C88A1", TextDisabled = "#525C72",
            Shadow = "#99000000", Sheen = "#12FFFFFF",
        },
    };

    public static ThemeProfile Paper { get; } = new()
    {
        Id = PaperId,
        Name = "纸白",
        Material = "opaque",
        Opacity = 1.0,
        Colors = new ThemeColors
        {
            // 暖白纸感：面板 #F6F5F1 带一点点米黄，卡片纯白浮在上面。
            // 文字用暖黑 #1A1915 而不是 #000，和米黄底同色温，读起来不刺。
            // 强调色选深青 #0F766E：冷色在暖底上跳得出来，又不像橙色那样抢图标。
            Panel = "#F6F5F1", PanelBorder = "#141B1A16", Surface = "#FFFFFF", SurfaceBorder = "#121B1A16",
            Footer = "#EFEDE7", TextPrimary = "#1A1915", TextSecondary = "#58564E",
            Accent = "#0F766E", Hover = "#EEECE6", IconSurface = "#EEECE6",
            Card = "#FFFFFF", Well = "#F0EEE8", Elevated = "#FAF9F6", CardBorder = "#141B1A16",
            Hairline = "#121B1A16", TextTertiary = "#78766C", TextDisabled = "#ABA99F",
            Shadow = "#141B1A16", Sheen = "#0AFFFFFF",
        },
    };

    public static ThemeProfile Mist { get; } = new()
    {
        Id = MistId,
        Name = "冷雾",
        Material = "opaque",
        Opacity = 1.0,
        Colors = new ThemeColors
        {
            // 冷灰蓝底 + 清晰描边，是四个里「最锐」的一版：边框不透明到能看见，
            // 适合白天用、或者显示器亮度压得比较低的时候。
            // 强调色 #2563EB 和深色主题的蓝是同一个色相，切皮肤时不会突然换调子。
            Panel = "#F2F4F8", PanelBorder = "#D5DCE8", Surface = "#FFFFFF", SurfaceBorder = "#E1E7F1",
            Footer = "#E9EEF6", TextPrimary = "#111620", TextSecondary = "#4C5668",
            Accent = "#2563EB", Hover = "#E7EDF7", IconSurface = "#E7EDF7",
            Card = "#FFFFFF", Well = "#E9EEF6", Elevated = "#F7F9FC", CardBorder = "#E1E7F1",
            Hairline = "#DCE3EE", TextTertiary = "#6C7686", TextDisabled = "#99A2B1",
            Shadow = "#14101828", Sheen = "#0AFFFFFF",
        },
    };

    // 顺序 = 设置页的排列顺序：先两深，后两浅。
    public static IReadOnlyList<ThemeProfile> All { get; } = [Graphite, DeepSpace, Paper, Mist];
}

// 强调色色板：与深浅色皮肤正交，默认紫罗兰。取值为设计令牌中的品牌强调色。
public sealed record ThemeAccent(
    string Id,
    string Name,
    string DarkPrimary,
    string LightPrimary,
    string DarkHover,
    string LightHover);

public static class ThemeAccents
{
    public const string DefaultId = "violet";

    public static IReadOnlyList<ThemeAccent> All { get; } =
    [
        new("violet", "紫罗兰", "#8B5CF6", "#7C3AED", "#A78BFA", "#8B5CF6"),
        new("cyan", "青色", "#06B6D4", "#0891B2", "#22D3EE", "#06B6D4"),
        new("amber", "琥珀", "#F59E0B", "#D97706", "#FBBF24", "#F59E0B"),
        new("blue", "蓝色", "#2563EB", "#2563EB", "#3B82F6", "#3B82F6"),
        new("mint", "薄荷", "#10B981", "#059669", "#34D399", "#10B981"),
        new("coral", "珊瑚", "#F43F5E", "#E11D48", "#FB7185", "#F43F5E"),
    ];

    public static ThemeAccent Default => All[0];

    // 按颜色反查强调色板，用于高亮当前选中项；自定义颜色返回 null。
    public static ThemeAccent? Match(string? color)
    {
        if (string.IsNullOrWhiteSpace(color))
        {
            return null;
        }

        var value = color.Trim();
        return All.FirstOrDefault(accent =>
            string.Equals(accent.DarkPrimary, value, StringComparison.OrdinalIgnoreCase)
            || string.Equals(accent.LightPrimary, value, StringComparison.OrdinalIgnoreCase));
    }

    // 按 Id 取强调色板；未知 Id 返回 null，交给调用方决定回退策略。
    public static ThemeAccent? Resolve(string? id) =>
        string.IsNullOrWhiteSpace(id)
            ? null
            : All.FirstOrDefault(accent => string.Equals(accent.Id, id, StringComparison.Ordinal));
}
