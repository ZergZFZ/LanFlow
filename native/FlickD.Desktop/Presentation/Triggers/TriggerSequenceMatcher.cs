using System;
using System.Collections.Generic;

namespace FlickD.Desktop.Presentation.Triggers;

public enum TriggerMatchResult
{
    None,
    Progress,
    Matched,
}

/// <summary>
/// 按键序列匹配状态机：按时间戳推进，超时或失配后重置。
/// 纯逻辑，不依赖键盘/窗口，便于单元测试。
/// </summary>
public sealed class TriggerSequenceMatcher
{
    private readonly IReadOnlyList<TriggerStroke> _strokes;
    private readonly long _timeoutMs;
    private int _nextIndex;
    private long _lastStrokeAt;
    private bool _hasLastStroke;

    public TriggerSequenceMatcher(TriggerGesture gesture)
        : this(gesture.Strokes, gesture.StrokeTimeoutMs)
    {
    }

    public TriggerSequenceMatcher(IReadOnlyList<TriggerStroke> strokes, long timeoutMs = TriggerGesture.DefaultStrokeTimeoutMs)
    {
        ArgumentNullException.ThrowIfNull(strokes);
        if (strokes.Count == 0) throw new ArgumentException("序列不能为空。", nameof(strokes));

        _strokes = strokes;
        _timeoutMs = Math.Max(0, timeoutMs);
    }

    public int ProgressCount => _nextIndex;

    public void Reset()
    {
        _nextIndex = 0;
        _hasLastStroke = false;
    }

    public TriggerMatchResult Feed(TriggerStroke stroke, long timestampMs)
    {
        if (_hasLastStroke && timestampMs - _lastStrokeAt > _timeoutMs)
        {
            Reset();
        }

        if (_strokes[_nextIndex] == stroke)
        {
            _nextIndex++;
            _lastStrokeAt = timestampMs;
            _hasLastStroke = true;
            if (_nextIndex < _strokes.Count) return TriggerMatchResult.Progress;

            _nextIndex = 0;
            return TriggerMatchResult.Matched;
        }

        // 失配时允许「当前按键就是新序列第一步」的重叠匹配（如连按三下 Alt）。
        if (_nextIndex > 0 && _strokes[0] == stroke)
        {
            _nextIndex = 1;
            _lastStrokeAt = timestampMs;
            _hasLastStroke = true;
            return _nextIndex == _strokes.Count ? TriggerMatchResult.Matched : TriggerMatchResult.Progress;
        }

        Reset();
        return TriggerMatchResult.None;
    }
}
