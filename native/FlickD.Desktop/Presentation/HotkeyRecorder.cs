using System;
using System.Collections.Generic;
using System.Windows.Input;
using System.Windows.Threading;
using FlickD.Desktop.Presentation.Triggers;

namespace FlickD.Desktop.Presentation;

/// <summary>
/// 挂到只读 TextBox 上的按键录制器：支持单组合键、双击修饰键（Alt,Alt）与多段序列（F1,F2）。
/// 聚焦开始录制，1 秒无输入自动完成；Esc 取消、Backspace/Delete 清空。
/// </summary>
public sealed class HotkeyRecorder : IDisposable
{
    private const string RecordingPlaceholder = "请按下按键…";
    // 与序列匹配超时保持一致：录制时任何两段间隔都不超过该值，保存后必然能再次触发。
    private static readonly TimeSpan DefaultFinishDelay = TimeSpan.FromMilliseconds(TriggerGesture.DefaultStrokeTimeoutMs);

    private readonly System.Windows.Controls.TextBox _box;
    private readonly KeyboardStrokeDetector _detector = new();
    private readonly DispatcherTimer _finishTimer;
    private readonly List<TriggerStroke> _strokes = [];
    private string _previousDisplay = string.Empty;
    private bool _recording;
    private bool _disposed;

    public HotkeyRecorder(System.Windows.Controls.TextBox box, TimeSpan? finishDelay = null)
    {
        _box = box ?? throw new ArgumentNullException(nameof(box));
        _finishTimer = new DispatcherTimer { Interval = finishDelay ?? DefaultFinishDelay };
        _finishTimer.Tick += (_, _) => Finish();

        _box.PreviewKeyDown += OnPreviewKeyDown;
        _box.PreviewKeyUp += OnPreviewKeyUp;
        _box.GotKeyboardFocus += OnGotKeyboardFocus;
        _box.LostKeyboardFocus += OnLostKeyboardFocus;
        _box.PreviewMouseLeftButtonDown += OnPreviewMouseLeftButtonDown;
    }

    public event EventHandler<TriggerGesture>? Recorded;

    /// <summary>录制开始/结束时通知外部暂停全局序列监听，避免边录边触发。</summary>
    public event EventHandler<bool>? RecordingStateChanged;

    public event EventHandler<string>? InvalidInput;

    public bool IsRecording => _recording;

    public void Show(string storage)
    {
        if (_recording) return;
        _box.Text = TriggerGestureText.Describe(storage);
    }

    public void Begin()
    {
        if (_disposed || _recording) return;

        _previousDisplay = _box.Text;
        _recording = true;
        _strokes.Clear();
        _detector.Reset();
        _finishTimer.Stop();
        _box.Text = RecordingPlaceholder;
        RecordingStateChanged?.Invoke(this, true);
    }

    public void Cancel()
    {
        if (!_recording) return;
        StopRecording();
        _box.Text = _previousDisplay;
    }

    public void Finish()
    {
        if (!_recording) return;
        StopRecording();

        if (TriggerGestureParser.TryCreate(_strokes, out var gesture))
        {
            _box.Text = gesture.Display;
            Recorded?.Invoke(this, gesture);
            return;
        }

        _box.Text = _previousDisplay;
        NotifyInvalid();
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        _finishTimer.Stop();
        _box.PreviewKeyDown -= OnPreviewKeyDown;
        _box.PreviewKeyUp -= OnPreviewKeyUp;
        _box.GotKeyboardFocus -= OnGotKeyboardFocus;
        _box.LostKeyboardFocus -= OnLostKeyboardFocus;
        _box.PreviewMouseLeftButtonDown -= OnPreviewMouseLeftButtonDown;
        if (_recording)
        {
            _recording = false;
            RecordingStateChanged?.Invoke(this, false);
        }
    }

    private void StopRecording()
    {
        _recording = false;
        _finishTimer.Stop();
        RecordingStateChanged?.Invoke(this, false);
    }

    private void OnGotKeyboardFocus(object sender, KeyboardFocusChangedEventArgs e) => Begin();

    private void OnLostKeyboardFocus(object sender, KeyboardFocusChangedEventArgs e) => Finish();

    private void OnPreviewMouseLeftButtonDown(object sender, MouseButtonEventArgs e)
    {
        if (!_recording) Begin();
    }

    private void OnPreviewKeyDown(object sender, KeyEventArgs e)
    {
        if (!_recording) return;

        var key = NormalizeKey(e);
        if (key == Key.Tab)
        {
            // 不吞 Tab，让焦点正常离开；离开时 Finish 会还原未完成的录制。
            Finish();
            return;
        }

        e.Handled = true;
        if (key == Key.Escape)
        {
            Cancel();
            return;
        }

        if (key is Key.Back or Key.Delete)
        {
            ClearStrokes();
            return;
        }

        ProcessKey(key, isDown: true);
    }

    private void OnPreviewKeyUp(object sender, KeyEventArgs e)
    {
        if (!_recording) return;
        e.Handled = true;
        ProcessKey(NormalizeKey(e), isDown: false);
    }

    private void ProcessKey(Key key, bool isDown)
    {
        if (key == Key.None) return;
        var virtualKey = KeyInterop.VirtualKeyFromKey(key);
        if (virtualKey == 0) return;

        var stroke = _detector.Process(virtualKey, isDown);
        if (stroke is null) return;

        var value = stroke.Value;
        if (value.IsModifierOnly && (value.Modifiers & TriggerModifiers.Windows) != 0)
        {
            InvalidInput?.Invoke(this, "Win 键不能单独作为双击键，请加修饰键或换一个组合。");
            return;
        }

        if (_strokes.Count >= TriggerGesture.MaxStrokes)
        {
            Finish();
            return;
        }

        _strokes.Add(value);
        UpdatePreview();

        if (_strokes.Count >= TriggerGesture.MaxStrokes)
        {
            Finish();
            return;
        }

        _finishTimer.Stop();
        _finishTimer.Start();
    }

    private void ClearStrokes()
    {
        _strokes.Clear();
        _detector.Reset();
        _finishTimer.Stop();
        _box.Text = RecordingPlaceholder;
    }

    private void UpdatePreview()
    {
        if (_strokes.Count == 0)
        {
            _box.Text = RecordingPlaceholder;
            return;
        }

        if (TriggerGestureParser.TryCreate(_strokes, out var gesture))
        {
            _box.Text = gesture.Display;
            return;
        }

        var only = _strokes[0];
        _box.Text = _strokes.Count == 1 && only.IsModifierOnly
            ? $"{TriggerGestureText.FormatStroke(only)}（再按一次组成双击）"
            : $"{TriggerGestureText.ToStorage(_strokes)}（需组合键）";
    }

    private void NotifyInvalid()
    {
        if (_strokes.Count == 0) return;

        var message = _strokes.Count == 1
            ? _strokes[0].IsModifierOnly
                ? "请再按一次同一个修饰键组成双击，或换一个组合键。"
                : "单个按键不能作为全局快捷键，请加修饰键或录制按键序列。"
            : "无法识别该按键序列，请重新录制。";
        InvalidInput?.Invoke(this, message);
    }

    private static Key NormalizeKey(KeyEventArgs e) => e.Key == Key.System ? e.SystemKey : e.Key;
}
