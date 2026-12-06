using System.Collections.Generic;

namespace FlickD.Desktop.Presentation.Triggers;

/// <summary>
/// 把键盘按下/抬起事件合成为「一步」：
/// - 普通键按下：立即产出一段（修饰键状态 + 键）；
/// - 修饰键单独按下后全部松开，且期间没有按其他键：产出一段纯修饰键（双击 Ctrl/Alt 的基础）。
/// </summary>
public sealed class KeyboardStrokeDetector
{
    private readonly HashSet<int> _pressedKeys = [];
    private TriggerModifiers _tapModifiers;
    private bool _tapHadNonModifier;

    public void Reset()
    {
        _pressedKeys.Clear();
        _tapModifiers = TriggerModifiers.None;
        _tapHadNonModifier = false;
    }

    public TriggerStroke? Process(int virtualKey, bool isDown)
    {
        if (virtualKey <= 0) return null;

        var modifier = TriggerGestureText.ModifierOf(virtualKey);
        if (isDown)
        {
            // 同一个键的自动重复只记第一次，避免按住不放刷出多段。
            if (!_pressedKeys.Add(virtualKey)) return null;

            if (modifier == TriggerModifiers.None)
            {
                _tapHadNonModifier = true;
                return new TriggerStroke(virtualKey, HeldModifiers());
            }

            // 从「没有任何修饰键按下」开始的一次按压才算 tap 会话；
            // Ctrl+Alt 这类组合 tap 会继续累加同一会话。
            if ((HeldModifiers() & ~modifier) == TriggerModifiers.None)
            {
                _tapModifiers = TriggerModifiers.None;
                _tapHadNonModifier = false;
            }

            _tapModifiers |= modifier;
            return null;
        }

        if (!_pressedKeys.Remove(virtualKey)) return null;
        if (modifier == TriggerModifiers.None) return null;

        if (HeldModifiers() != TriggerModifiers.None) return null;

        var tapModifiers = _tapModifiers;
        var hadNonModifier = _tapHadNonModifier;
        _tapModifiers = TriggerModifiers.None;
        _tapHadNonModifier = false;

        return !hadNonModifier && tapModifiers != TriggerModifiers.None
            ? new TriggerStroke(0, tapModifiers)
            : null;
    }

    private TriggerModifiers HeldModifiers()
    {
        var modifiers = TriggerModifiers.None;
        foreach (var virtualKey in _pressedKeys)
        {
            modifiers |= TriggerGestureText.ModifierOf(virtualKey);
        }

        return modifiers;
    }
}
