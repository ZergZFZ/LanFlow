using System;
using System.Windows;
using System.Windows.Media;
using FlickD.Desktop.Models;

namespace FlickD.Desktop.Presentation;

public sealed class ThemeResourceUpdater
{
    public void Apply(ResourceDictionary resources, ThemeColors colors)
    {
        ArgumentNullException.ThrowIfNull(resources);
        ArgumentNullException.ThrowIfNull(colors);

        var accent = ResolveAccent(colors);

        Set(resources, "WindowBackgroundBrush", colors.Panel);
        Set(resources, "SurfaceBrush", colors.Surface);
        Set(resources, "ItemHoverBrush", colors.Hover);
        Set(resources, "ItemSelectedBrush", accent.Soft);
        Set(resources, "PrimaryTextBrush", colors.TextPrimary);
        Set(resources, "SecondaryTextBrush", colors.TextSecondary);
        Set(resources, "TextTertiaryBrush", Or(colors.TextTertiary, colors.TextSecondary));
        Set(resources, "TextDisabledBrush", Or(colors.TextDisabled, colors.TextSecondary));
        Set(resources, "FocusBorderBrush", accent.Primary);
        Set(resources, "GroupTabSelectedBrush", accent.Primary);
        Set(resources, "WindowBorderBrush", colors.PanelBorder);
        Set(resources, "DividerBrush", colors.SurfaceBorder);
        Set(resources, "MutedSurfaceBrush", colors.Footer);
        Set(resources, "IconSurfaceBrush", colors.IconSurface);
        Set(resources, "DragIndicatorBrush", accent.Primary);

        // Tools3000 语义层：卡片、凹陷、悬浮、细线、阴影与高光。
        Set(resources, "CardBrush", Or(colors.Card, colors.Surface));
        Set(resources, "WellBrush", Or(colors.Well, colors.Footer));
        Set(resources, "ElevatedBrush", Or(colors.Elevated, colors.Surface));
        Set(resources, "CardBorderBrush", Or(colors.CardBorder, colors.SurfaceBorder));
        Set(resources, "HairlineBrush", Or(colors.Hairline, colors.SurfaceBorder));
        Set(resources, "ShadowBrush", Or(colors.Shadow, "#66000000"));
        Set(resources, "SheenBrush", Or(colors.Sheen, "#0FFFFFFF"));

        // 滑块未填充轨道：从 Surface 向文字色提亮 22%。深色主题得到 #4B4B4B，浅色主题得到 #CCCCCC，
        // 一套算法覆盖两种底色，避免写死灰值在浅色下变成脏线。
        Set(resources, "SliderTrackBrush",
            Blend(ParseOr(colors.Surface, "#181818"), ParseOr(colors.TextPrimary, "#FFFFFF"), 0.22));

        Set(resources, "AccentBrush", accent.Primary);
        Set(resources, "AccentHoverBrush", accent.Hover);
        Set(resources, "AccentSoftBrush", accent.Soft);
        Set(resources, "AccentGlowBrush", accent.Glow);

        // 琥珀等高亮强调色使用深色前景，保证强调按钮文字可读。
        Set(resources, "PrimaryOnAccentTextBrush",
            Luminance(accent.Primary) > 0.62 ? Color.FromRgb(0x18, 0x18, 0x1B) : Colors.White);

        // Transitional aliases keep secondary windows and older local styles compatible.
        Set(resources, "PanelBrush", colors.Panel);
        Set(resources, "PanelBackground", colors.Panel);
        Set(resources, "PanelBorderBrush", colors.PanelBorder);
        Set(resources, "SurfaceBorderBrush", colors.SurfaceBorder);
        Set(resources, "FooterBrush", colors.Footer);
        Set(resources, "BorderBrush", colors.PanelBorder);
        Set(resources, "TextPrimaryBrush", colors.TextPrimary);
        Set(resources, "TextSecondaryBrush", colors.TextSecondary);
        Set(resources, "SelectedTileBrush", accent.Primary);
        Set(resources, "HoverBrush", colors.Hover);
    }

    // 强调色：colors.Accent 是唯一来源；命中 6 色板时使用其预设 hover，自定义色则向白色提亮。
    private static (Color Primary, Color Hover, Color Soft, Color Glow) ResolveAccent(ThemeColors colors)
    {
        var primary = ParseOr(colors.Accent, ThemeAccents.Default.DarkPrimary);
        var isLight = IsLight(colors.Panel);
        var matched = ThemeAccents.Match(colors.Accent);
        var hover = matched is null
            ? BlendTowardWhite(primary, 0.18)
            : ParseOr(isLight ? matched.LightHover : matched.DarkHover, colors.Accent);

        return (primary, hover, WithAlpha(primary, 0x29), WithAlpha(primary, 0x59));
    }

    private static bool IsLight(string? panel) => Luminance(ParseOr(panel, "#111216")) > 0.5;

    private static double Luminance(Color color) =>
        (0.2126 * color.R + 0.7152 * color.G + 0.0722 * color.B) / 255.0;

    private static Color BlendTowardWhite(Color color, double amount) => Color.FromRgb(
        (byte)Math.Round(color.R + (255 - color.R) * amount),
        (byte)Math.Round(color.G + (255 - color.G) * amount),
        (byte)Math.Round(color.B + (255 - color.B) * amount));

    // 从 from 向 to 插值，amount 取 0..1。用于按主题推导中间灰。
    private static Color Blend(Color from, Color to, double amount) => Color.FromRgb(
        (byte)Math.Round(from.R + (to.R - from.R) * amount),
        (byte)Math.Round(from.G + (to.G - from.G) * amount),
        (byte)Math.Round(from.B + (to.B - from.B) * amount));

    private static Color WithAlpha(Color color, byte alpha) => Color.FromArgb(alpha, color.R, color.G, color.B);

    private static string Or(string? value, string fallback) => string.IsNullOrWhiteSpace(value) ? fallback : value;

    private static Color ParseOr(string? value, string fallback) =>
        TryParse(value, out var color) ? color : ParseOr(fallback, "#111216");

    private static bool TryParse(string? value, out Color color)
    {
        color = default;
        if (string.IsNullOrWhiteSpace(value))
        {
            return false;
        }

        try
        {
            color = (Color)ColorConverter.ConvertFromString(value)!;
            return true;
        }
        catch
        {
            return false;
        }
    }

    private static void Set(ResourceDictionary resources, string key, string? value)
    {
        if (TryParse(value, out var color))
        {
            Set(resources, key, color);
        }
    }

    private static void Set(ResourceDictionary resources, string key, Color color)
    {
        var brush = new SolidColorBrush(color);
        if (brush.CanFreeze)
        {
            brush.Freeze();
        }

        resources[key] = brush;
    }
}
