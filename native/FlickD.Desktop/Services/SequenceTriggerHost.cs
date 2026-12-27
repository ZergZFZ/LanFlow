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
    private readonly object _matchGate = new();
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

        lock (_matchGate)
        {
            var existing = Find(id);
            if (existing is null)
            {
                _bindings.Add(new Binding
                {
                    Id = id,
                    Matcher = new TriggerSequenceMatcher(gesture),
                    Action = action,
                });
                return;
            }

            existing.Matcher = new TriggerSequenceMatcher(gesture);
            existing.Action = action;
            existing.Enabled = true;
        }
    }

    public void ClearBinding(string id)
    {
        bool empty;
        lock (_matchGate)
        {
            var existing = Find(id);
            if (existing is not null) _bindings.Remove(existing);
            empty = _bindings.Count == 0;
        }
        if (empty) StopListening();
    }

    public void SetBindingEnabled(string id, bool enabled)
    {
        lock (_matchGate)
        {
            var existing = Find(id);
            if (existing is null) return;
            existing.Enabled = enabled;
            existing.Matcher.Reset();
        }
    }

    public bool IsBindingActive(string id)
    {
        var existing = Find(id);
        return existing is not null && existing.Enabled && _started && !_suspended;
    }

    /// <summary>录制快捷键时临时暂停匹配，避免边录边触发。</summary>
    public void SetSuspended(bool suspended)
    {
        lock (_matchGate)
        {
            if (_suspended == suspended) return;
            _suspended = suspended;
            ResetMatching();
        }
    }

    // Windows 不通知低级钩子已被超时移除。用户明确重新注册时，无条件重装，保留两套绑定和暂停状态。
    internal bool RestartIfBound(out int errorCode)
    {
        errorCode = 0;
        if (_bindings.Count == 0) return true;
        StopListening();
        return TryInstall(out errorCode);
    }

    public void Dispose()
    {
        lock (_matchGate)
        {
            if (_disposed) return;
            _disposed = true;
            _bindings.Clear();
        }
        StopListening();
        _source.Dispose();
    }

    private void OnKeyEvent(KeyboardEvent keyEvent)
    {
        if (keyEvent.IsInjected) return;
        List<Action>? matched = null;
        lock (_matchGate)
        {
            if (_disposed || _suspended) return;
            var stroke = _detector.Process(keyEvent.VirtualKey, keyEvent.IsDown);
            if (stroke is null) return;

            foreach (var binding in _bindings)
            {
                if (!binding.Enabled) continue;
                if (binding.Matcher.Feed(stroke.Value, keyEvent.TimestampMs) == TriggerMatchResult.Matched)
                    (matched ??= []).Add(binding.Action);
            }
        }
        // 不持锁派发动作；生产环境始终异步送到 UI Dispatcher。
        if (matched is not null)
            foreach (var action in matched) _dispatch(action);
    }

    private Binding? Find(string id)
    {
        foreach (var binding in _bindings)
        {
            if (string.Equals(binding.Id, id, StringComparison.Ordinal)) return binding;
        }

        return null;
    }

    // 不持有 _matchGate 等待消息线程退出，否则可能与正在执行的回调死锁。
    private void StopListening()
    {
        if (!_started) return;
        _source.KeyEvent -= OnKeyEvent;
        _source.Stop();
        _started = false;
        lock (_matchGate) ResetMatching();
    }

    private void ResetMatching()
    {
        _detector.Reset();
        foreach (var binding in _bindings) binding.Matcher.Reset();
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
        public TriggerSequenceMatcher Matcher = null!;
        public Action Action = static () => { };
        public bool Enabled = true;
    }
}
