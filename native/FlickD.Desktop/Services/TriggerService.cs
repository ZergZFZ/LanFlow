using System;
using System.Windows;
using FlickD.Desktop.Presentation.Triggers;

namespace FlickD.Desktop.Services;

/// <summary>
/// 全局触发的统一门面：
/// - 单段「修饰键 + 键」继续交给 <see cref="HotkeyService"/>（RegisterHotKey），保留占用重试、开机自启恢复等行为；
/// - 双击 Ctrl/Alt、F1→F2 等序列交给 <see cref="SequenceTriggerHost"/> 的键盘监听匹配。
/// 对外方法面与 HotkeyService 保持一致，MainWindow 只替换字段类型即可。
/// </summary>
public sealed class TriggerService : IDisposable
{
    private readonly HotkeyService _chordService;
    private readonly SequenceTriggerHost _sequenceHost;
    private readonly string _bindingId;
    private Window? _window;
    private Action? _action;
    private TriggerGesture? _sequence;
    private string _currentTrigger = string.Empty;
    private bool _isPaused;
    private HotkeyRegistrationFailure _failureKind;
    private int _lastErrorCode;

    public TriggerService(int hotkeyId, SequenceTriggerHost sequenceHost, string bindingId)
    {
        _chordService = new HotkeyService(hotkeyId);
        _sequenceHost = sequenceHost ?? throw new ArgumentNullException(nameof(sequenceHost));
        ArgumentException.ThrowIfNullOrWhiteSpace(bindingId);
        _bindingId = bindingId;
    }

    public bool IsRegistered => _sequence is null
        ? _chordService.IsRegistered
        : _sequenceHost.IsBindingActive(_bindingId) && !_isPaused;

    public bool IsEnabled => IsRegistered;

    public bool IsPaused => _sequence is null ? _chordService.IsPaused : _isPaused;

    public HotkeyRegistrationFailure LastFailureKind => _failureKind;

    public int LastErrorCode => _lastErrorCode;

    public bool Register(Window window, Action onTriggered, string hotkey)
    {
        ArgumentNullException.ThrowIfNull(window);
        ArgumentNullException.ThrowIfNull(onTriggered);
        _window = window;
        _action = onTriggered;

        if (!TriggerGestureParser.TryParse(hotkey, out var gesture))
        {
            SetFailure(HotkeyRegistrationFailure.InvalidHotkey, 0);
            return false;
        }

        if (gesture.IsLegacyChord)
        {
            var previousSequence = _sequence;
            _sequenceHost.ClearBinding(_bindingId);
            _sequence = null;

            if (_chordService.Register(window, onTriggered, gesture.Storage))
            {
                _currentTrigger = gesture.Storage;
                _isPaused = false;
                SetFailure(HotkeyRegistrationFailure.None, 0);
                return true;
            }

            SyncChordFailure();
            if (previousSequence is not null) RestoreSequence(previousSequence);
            return false;
        }

        var previous = _sequence;
        _chordService.ReleaseRegistration();

        if (_isPaused)
        {
            // 保持“已配置但暂停”的状态，托盘恢复时 SetEnabled(true) 会重新挂载。
            _sequence = gesture;
            _currentTrigger = gesture.Storage;
            _sequenceHost.ClearBinding(_bindingId);
            SetFailure(HotkeyRegistrationFailure.Paused, 0);
            return false;
        }

        _sequenceHost.SetBinding(_bindingId, gesture, onTriggered);
        if (!_sequenceHost.TryInstall(out var errorCode))
        {
            _sequenceHost.ClearBinding(_bindingId);
            _sequence = previous;
            if (previous is not null) RestoreSequence(previous);
            SetFailure(HotkeyRegistrationFailure.HookUnavailable, errorCode);
            return false;
        }

        _sequence = gesture;
        _currentTrigger = gesture.Storage;
        _sequenceHost.SetBindingEnabled(_bindingId, true);
        SetFailure(HotkeyRegistrationFailure.None, 0);
        return true;
    }

    public bool TryRegister(string hotkey)
    {
        if (!TriggerGestureParser.TryParse(hotkey, out var gesture))
        {
            SetFailure(HotkeyRegistrationFailure.InvalidHotkey, 0);
            return false;
        }

        var previousSequence = _sequence;
        var previousTrigger = _currentTrigger;
        var previousPaused = _isPaused;
        var previousChordRegistered = _chordService.IsRegistered;

        if (gesture.IsLegacyChord)
        {
            _sequenceHost.ClearBinding(_bindingId);

            if (_window is null || !_chordService.Attach(_window))
            {
                SetFailure(HotkeyRegistrationFailure.SourceNotReady, 0);
                RestorePrevious(previousSequence, previousTrigger, previousChordRegistered);
                return false;
            }

            var registered = _chordService.TryRegister(gesture.Storage);
            if (registered)
            {
                _sequence = null;
                _currentTrigger = gesture.Storage;
                _isPaused = false;
                SetFailure(HotkeyRegistrationFailure.None, 0);
                return true;
            }

            _isPaused = previousPaused;
            RestorePrevious(previousSequence, previousTrigger, previousChordRegistered);
            SyncChordFailure();
            return false;
        }

        _chordService.ReleaseRegistration();
        _sequenceHost.SetBinding(_bindingId, gesture, BoundAction);
        if (!_sequenceHost.TryInstall(out var errorCode))
        {
            _sequenceHost.ClearBinding(_bindingId);
            _sequence = previousSequence;
            _isPaused = previousPaused;
            RestorePrevious(previousSequence, previousTrigger, previousChordRegistered);
            SetFailure(HotkeyRegistrationFailure.HookUnavailable, errorCode);
            return false;
        }

        _sequence = gesture;
        _currentTrigger = gesture.Storage;
        _isPaused = false;
        _sequenceHost.SetBindingEnabled(_bindingId, true);
        SetFailure(HotkeyRegistrationFailure.None, 0);
        return true;
    }

    public bool SetEnabled(bool enabled)
    {
        if (_sequence is null)
        {
            var changed = _chordService.SetEnabled(enabled);
            SyncChordFailure();
            return changed;
        }

        if (!enabled)
        {
            _isPaused = true;
            _sequenceHost.SetBindingEnabled(_bindingId, false);
            SetFailure(HotkeyRegistrationFailure.None, 0);
            return true;
        }

        _isPaused = false;
        _sequenceHost.SetBinding(_bindingId, _sequence, BoundAction);
        if (!_sequenceHost.TryInstall(out var errorCode))
        {
            _isPaused = true;
            SetFailure(HotkeyRegistrationFailure.HookUnavailable, errorCode);
            return false;
        }

        _sequenceHost.SetBindingEnabled(_bindingId, true);
        SetFailure(HotkeyRegistrationFailure.None, 0);
        return true;
    }

    public void Dispose()
    {
        _sequenceHost.ClearBinding(_bindingId);
        _chordService.Dispose();
    }

    private Action BoundAction => () => _action?.Invoke();

    private void RestorePrevious(TriggerGesture? sequence, string trigger, bool chordWasRegistered)
    {
        if (sequence is not null)
        {
            RestoreSequence(sequence);
            return;
        }

        _sequence = null;
        if (chordWasRegistered && _window is not null)
        {
            _chordService.Register(_window, BoundAction, trigger);
        }
    }

    private void RestoreSequence(TriggerGesture sequence)
    {
        _sequence = sequence;
        _sequenceHost.SetBinding(_bindingId, sequence, BoundAction);
        if (_sequenceHost.TryInstall(out _))
        {
            _sequenceHost.SetBindingEnabled(_bindingId, true);
        }
    }

    private void SyncChordFailure()
    {
        _failureKind = _chordService.LastFailureKind;
        _lastErrorCode = _chordService.LastErrorCode;
    }

    private void SetFailure(HotkeyRegistrationFailure kind, int errorCode)
    {
        _failureKind = kind;
        _lastErrorCode = errorCode;
    }
}
