using System;
using System.Collections.Generic;
using System.Linq;
using System.Windows.Input;

namespace FlickD.Desktop.Presentation.Triggers;

[Flags]
public enum TriggerModifiers
{
    None = 0,
    Control = 1,
    Alt = 2,
    Shift = 4,
    Windows = 8,
}

/// <summary>
/// 序列中的一步：带修饰键的按键，或只按了修饰键（VirtualKey = 0，用于双击 Ctrl/Alt）。
/// </summary>
public readonly record struct TriggerStroke(int VirtualKey, TriggerModifiers Modifiers)
{
    public bool IsModifierOnly => VirtualKey == 0;
}

/// <summary>
/// 一条已解析的触发手势：单段组合键沿用 RegisterHotKey，多段/纯修饰键序列由键盘监听匹配。
/// 存储格式沿用热键字符串：段之间用逗号分隔，如 "Alt+Space"、"Alt,Alt"、"F1,F2"。
/// </summary>
public sealed class TriggerGesture
{
    public const int MaxStrokes = 4;
    public const int DefaultStrokeTimeoutMs = 1000;

    public TriggerGesture(IReadOnlyList<TriggerStroke> strokes, int strokeTimeoutMs = DefaultStrokeTimeoutMs)
    {
        ArgumentNullException.ThrowIfNull(strokes);
        if (strokes.Count == 0)
        {
            throw new ArgumentException("触发手势至少包含一段。", nameof(strokes));
        }

        Strokes = strokes;
        StrokeTimeoutMs = strokeTimeoutMs;
        Storage = string.Join(",", strokes.Select(TriggerGestureText.FormatStroke));
        Display = BuildDisplay(strokes);
    }

    public IReadOnlyList<TriggerStroke> Strokes { get; }

    public int StrokeTimeoutMs { get; }

    /// <summary>可直接交给 Settings.Hotkey / ScreenshotHotkey 的规范字符串。</summary>
    public string Storage { get; }

    /// <summary>设置页与状态栏展示用的可读文本。</summary>
    public string Display { get; }

    /// <summary>单段且带修饰键：继续走 Win32 RegisterHotKey，保持原有可靠性。</summary>
    public bool IsLegacyChord =>
        Strokes.Count == 1 && !Strokes[0].IsModifierOnly && Strokes[0].Modifiers != TriggerModifiers.None;

    public bool IsSameAs(TriggerGesture other) =>
        other is not null && string.Equals(Storage, other.Storage, StringComparison.OrdinalIgnoreCase);

    private static string BuildDisplay(IReadOnlyList<TriggerStroke> strokes)
    {
        if (strokes.Count == 2 && strokes[0] == strokes[1])
        {
            return strokes[0].IsModifierOnly
                ? $"双击 {TriggerGestureText.FormatModifiers(strokes[0].Modifiers)}"
                : $"{TriggerGestureText.FormatStroke(strokes[0])} ×2";
        }

        return string.Join(" → ", strokes.Select(TriggerGestureText.FormatStroke));
    }
}

public static class TriggerGestureText
{
    private const int VkShift = 0x10;
    private const int VkControl = 0x11;
    private const int VkMenu = 0x12;
    private const int VkLShift = 0xA0;
    private const int VkRShift = 0xA1;
    private const int VkLControl = 0xA2;
    private const int VkRControl = 0xA3;
    private const int VkLMenu = 0xA4;
    private const int VkRMenu = 0xA5;
    private const int VkLWin = 0x5B;
    private const int VkRWin = 0x5C;

    // 旧版 TryNormalize 会去掉 "Oem" 前缀，历史配置里可能存在 "Ctrl+Plus" 这类名字；
    // 这里保留别名解析，但新写入一律使用完整枚举名，保证往返不丢。
    private static readonly Dictionary<string, Key> KeyAliases = new(StringComparer.OrdinalIgnoreCase)
    {
        ["Esc"] = Key.Escape,
        ["Return"] = Key.Enter,
        ["Plus"] = Key.OemPlus,
        ["Minus"] = Key.OemMinus,
        ["Comma"] = Key.OemComma,
        ["Period"] = Key.OemPeriod,
        ["Question"] = Key.OemQuestion,
        ["Tilde"] = Key.OemTilde,
        ["OpenBrackets"] = Key.OemOpenBrackets,
        ["Pipe"] = Key.OemPipe,
        ["CloseBrackets"] = Key.OemCloseBrackets,
        ["Quotes"] = Key.OemQuotes,
        ["Backslash"] = Key.OemBackslash,
        ["Semicolon"] = Key.OemSemicolon,
    };

    public static string FormatModifiers(TriggerModifiers modifiers)
    {
        var parts = new List<string>(4);
        if ((modifiers & TriggerModifiers.Control) != 0) parts.Add("Ctrl");
        if ((modifiers & TriggerModifiers.Alt) != 0) parts.Add("Alt");
        if ((modifiers & TriggerModifiers.Shift) != 0) parts.Add("Shift");
        if ((modifiers & TriggerModifiers.Windows) != 0) parts.Add("Win");
        return string.Join('+', parts);
    }

    public static string FormatStroke(TriggerStroke stroke)
    {
        var modifiers = FormatModifiers(stroke.Modifiers);
        if (stroke.IsModifierOnly)
        {
            return modifiers;
        }

        var key = KeyInterop.KeyFromVirtualKey(stroke.VirtualKey);
        var keyName = key != Key.None ? key.ToString() : $"VK{stroke.VirtualKey:X2}";
        return modifiers.Length == 0 ? keyName : modifiers + "+" + keyName;
    }

    public static string ToStorage(IReadOnlyList<TriggerStroke> strokes) =>
        string.Join(",", strokes.Select(FormatStroke));

    /// <summary>展示用：无法解析时原样返回，避免状态栏出现空文案。</summary>
    public static string Describe(string storage) =>
        TriggerGestureParser.TryParse(storage, out var gesture) ? gesture.Display : storage;

    public static TriggerModifiers ModifierOf(int virtualKey) => virtualKey switch
    {
        VkShift or VkLShift or VkRShift => TriggerModifiers.Shift,
        VkControl or VkLControl or VkRControl => TriggerModifiers.Control,
        VkMenu or VkLMenu or VkRMenu => TriggerModifiers.Alt,
        VkLWin or VkRWin => TriggerModifiers.Windows,
        _ => TriggerModifiers.None,
    };

    internal static bool TryParseModifier(string token, out TriggerModifiers modifier)
    {
        switch (token.ToUpperInvariant())
        {
            case "CTRL":
            case "CONTROL":
                modifier = TriggerModifiers.Control;
                return true;
            case "ALT":
                modifier = TriggerModifiers.Alt;
                return true;
            case "SHIFT":
                modifier = TriggerModifiers.Shift;
                return true;
            case "WIN":
            case "WINDOWS":
                modifier = TriggerModifiers.Windows;
                return true;
            default:
                modifier = TriggerModifiers.None;
                return false;
        }
    }

    internal static bool TryResolveKey(string token, out int virtualKey)
    {
        virtualKey = 0;
        if (string.IsNullOrWhiteSpace(token)) return false;

        if (token.Length > 2 && token[0] == 'V' && token[1] == 'K'
            && int.TryParse(token[2..], System.Globalization.NumberStyles.HexNumber, null, out var raw))
        {
            virtualKey = raw;
            return raw > 0;
        }

        if (!TryParseKeyName(token, out var key)) return false;
        if (IsModifierKey(key) || key == Key.None) return false;

        virtualKey = KeyInterop.VirtualKeyFromKey(key);
        return virtualKey != 0;
    }

    private static bool TryParseKeyName(string token, out Key key)
    {
        if (Enum.TryParse(token, ignoreCase: true, out key) && Enum.IsDefined(key))
        {
            return true;
        }

        return KeyAliases.TryGetValue(token, out key);
    }

    private static bool IsModifierKey(Key key) => key is
        Key.LeftCtrl or Key.RightCtrl or
        Key.LeftAlt or Key.RightAlt or
        Key.LeftShift or Key.RightShift or
        Key.LWin or Key.RWin or
        Key.System;
}

public static class TriggerGestureParser
{
    /// <summary>
    /// 解析配置中的触发表述。规则：
    /// 单段必须是「修饰键 + 非修饰键」；两段以上允许双击修饰键（Alt,Alt）与裸键序列（F1,F2）。
    /// </summary>
    public static bool TryParse(string value, out TriggerGesture gesture)
    {
        gesture = null!;
        if (string.IsNullOrWhiteSpace(value)) return false;

        var parts = value.Split([',', '，'], StringSplitOptions.TrimEntries | StringSplitOptions.RemoveEmptyEntries);
        if (parts.Length == 0 || parts.Length > TriggerGesture.MaxStrokes) return false;

        var strokes = new List<TriggerStroke>(parts.Length);
        foreach (var part in parts)
        {
            if (!TryParseStroke(part, out var stroke)) return false;
            strokes.Add(stroke);
        }

        if (parts.Length == 1)
        {
            var only = strokes[0];
            // 单次修饰键需要再按一次组成双击；单裸键会全局吞键风险过高，都不接受。
            if (only.IsModifierOnly || only.Modifiers == TriggerModifiers.None) return false;
        }

        return TryCreate(strokes, out gesture);
    }

    public static bool TryParseStroke(string text, out TriggerStroke stroke)
    {
        stroke = default;
        if (string.IsNullOrWhiteSpace(text)) return false;

        var tokens = text.Split('+', StringSplitOptions.TrimEntries | StringSplitOptions.RemoveEmptyEntries);
        if (tokens.Length == 0) return false;

        var modifiers = TriggerModifiers.None;
        string? keyToken = null;
        foreach (var token in tokens)
        {
            if (TriggerGestureText.TryParseModifier(token, out var modifier))
            {
                modifiers |= modifier;
                continue;
            }

            if (keyToken is not null) return false;
            keyToken = token;
        }

        if (keyToken is null)
        {
            // 纯修饰键段：只用于序列中的单击（如 Alt,Alt）。
            if (modifiers == TriggerModifiers.None) return false;
            // 单独按 Win 会打开开始菜单，不能作为触发段。
            if ((modifiers & TriggerModifiers.Windows) != 0) return false;
            stroke = new TriggerStroke(0, modifiers);
            return true;
        }

        if (!TriggerGestureText.TryResolveKey(keyToken, out var virtualKey)) return false;
        stroke = new TriggerStroke(virtualKey, modifiers);
        return true;
    }

    public static bool TryCreate(IReadOnlyList<TriggerStroke> strokes, out TriggerGesture gesture)
    {
        gesture = null!;
        if (strokes.Count == 0 || strokes.Count > TriggerGesture.MaxStrokes) return false;
        if (strokes.Count == 1)
        {
            var only = strokes[0];
            if (only.IsModifierOnly || only.Modifiers == TriggerModifiers.None) return false;
        }

        foreach (var stroke in strokes)
        {
            if (stroke.IsModifierOnly && (stroke.Modifiers == TriggerModifiers.None
                                          || (stroke.Modifiers & TriggerModifiers.Windows) != 0))
            {
                return false;
            }
        }

        gesture = new TriggerGesture(strokes);
        return true;
    }
}
