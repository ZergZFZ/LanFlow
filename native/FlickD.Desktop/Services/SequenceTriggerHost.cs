using System;
using System.Collections.Generic;
using System.Threading;
using FlickD.Desktop.Presentation.Triggers;

namespace FlickD.Desktop.Services;

/// <summary>
/// 共享一份键盘监听，按 id 挂载多个按键序列触发（全局唤出、截图等）。
/// 单段组合键仍由 HotkeyService 走 RegisterHotKey，本类只处理需要观察的序列。
/// </summary>
public sealed class SequenceTriggerHost : IDisposable
{
    private readonly IKeyboardEventSource _source;
    private readonly Action<Action> _dispatch;
    private readonly KeyboardStrokeDetector _detector = new();
    private readonly List<Binding> _bindings = [];
    private bool _started;
    private bool _suspended;
    private bool _disposed;

    public SequenceTriggerHost(IKeyboardEventSource source, Action<Action>? dispatch = null)
    {
        _source = source ?? throw new ArgumentNullException(nameof(source));
        _dispatch = dispatch ?? CreateDefaultDispatcher();
    }

    public bool IsStarted => _started;

    public bool IsSuspended => _suspended;

    public bool TryInstall(out int errorCode)
    {
        if (_disposed)
        {
            errorCode = -1;
            return false;
        }

        if (_started)
        {
            errorCode = 0;
            return true;
        }

        if (!_source.TryStart(out errorCode))
        {
            return false;
        }

        _source.KeyEvent += OnKeyEvent;
        _started = true;
        return true;
    }

    public void SetBinding(string id, TriggerGesture gesture, Action action)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(id);
        ArgumentNullException.ThrowIfNull(gesture);
        ArgumentNullException.ThrowIfNull(action);

        var existing = Find(id);
        if (existing is null)
        {
            _bindings.Add(new Binding
            {
                Id = id,
                Gesture = gesture,
                Matcher = new TriggerSequenceMatcher(gesture),
                Action = action,
            });
            return;
        }

        existing.Gesture = gesture;
        existing.Matcher = new TriggerSequenceMatcher(gesture);
        existing.Action = action;
        existing.Enabled = true;
    }

    public void ClearBinding(string id)
    {
        var existing = Find(id);
        if (existing is not null) _bindings.Remove(existing);
        if (_bindings.Count == 0) StopIfIdle();
    }

    public void SetBindingEnabled(string id, bool enabled)
    {
        var existing = Find(id);
        if (existing is null) return;

        existing.Enabled = enabled;
        existing.Matcher.Reset();
    }

    public bool IsBindingActive(string id)
    {
        var existing = Find(id);
        return existing is not null && existing.Enabled && _started && !_suspended;
    }

    /// <summary>录制快捷键时临时暂停匹配，避免边录边触发。</summary>
    public void SetSuspended(bool suspended)
    {
        if (_suspended == suspended) return;
        _suspended = suspended;
        _detector.Reset();
        foreach (var binding in _bindings)
        {
            binding.Matcher.Reset();
        }
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        if (_started)
        {
            _source.KeyEvent -= OnKeyEvent;
            _source.Stop();
            _started = false;
        }

        _bindings.Clear();
        _source.Dispose();
    }

    private void OnKeyEvent(KeyboardEvent keyEvent)
    {
        if (_disposed || _suspended || keyEvent.IsInjected) return;

        var stroke = _detector.Process(keyEvent.VirtualKey, keyEvent.IsDown);
        if (stroke is null) return;

        foreach (var binding in _bindings)
        {
            if (!binding.Enabled) continue;
            if (binding.Matcher.Feed(stroke.Value, keyEvent.TimestampMs) != TriggerMatchResult.Matched) continue;

            var action = binding.Action;
            _dispatch(() => action());
        }
    }

    private Binding? Find(string id)
    {
        foreach (var binding in _bindings)
        {
            if (string.Equals(binding.Id, id, StringComparison.Ordinal)) return binding;
        }

        return null;
    }

    // 没有序列绑定后卸载钩子，避免用户改回组合键后仍有常驻键盘监听。
    private void StopIfIdle()
    {
        if (!_started) return;
        _source.KeyEvent -= OnKeyEvent;
        _source.Stop();
        _started = false;
        _detector.Reset();
    }

    private static Action<Action> CreateDefaultDispatcher()
    {
        var context = SynchronizationContext.Current;
        return context is null
            ? static action => action()
            : action => context.Post(static state => ((Action)state!)(), action);
    }

    private sealed class Binding
    {
        public string Id = string.Empty;
        public TriggerGesture Gesture = null!;
        public TriggerSequenceMatcher Matcher = null!;
        public Action Action = static () => { };
        public bool Enabled = true;
    }
}
