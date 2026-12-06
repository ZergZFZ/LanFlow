using FlickD.Desktop.Presentation.Triggers;
using Xunit;

namespace FlickD.Desktop.Tests;

public class TriggerSequenceMatcherTests
{
    private static readonly TriggerStroke AltTap = new(0, TriggerModifiers.Alt);
    private static readonly TriggerStroke CtrlTap = new(0, TriggerModifiers.Control);
    private static readonly TriggerStroke F1 = new(0x70, TriggerModifiers.None);
    private static readonly TriggerStroke F2 = new(0x71, TriggerModifiers.None);

    private static TriggerSequenceMatcher CreateMatcher(params TriggerStroke[] strokes) =>
        new(strokes, TriggerGesture.DefaultStrokeTimeoutMs);

    [Fact]
    public void DoubleAlt_WithinTimeout_MatchesOnSecondTap()
    {
        var matcher = CreateMatcher(AltTap, AltTap);

        Assert.Equal(TriggerMatchResult.Progress, matcher.Feed(AltTap, 0));
        Assert.Equal(TriggerMatchResult.Matched, matcher.Feed(AltTap, 400));
    }

    [Fact]
    public void DoubleAlt_AfterTimeout_StartsNewSequenceInsteadOfMatching()
    {
        var matcher = CreateMatcher(AltTap, AltTap);

        Assert.Equal(TriggerMatchResult.Progress, matcher.Feed(AltTap, 0));
        // 超时后这一下应被视为新序列的第一步，而不是完成双击。
        Assert.Equal(TriggerMatchResult.Progress, matcher.Feed(AltTap, TriggerGesture.DefaultStrokeTimeoutMs + 1));
    }

    [Fact]
    public void Mismatch_ResetsProgress()
    {
        var matcher = CreateMatcher(AltTap, AltTap);

        Assert.Equal(TriggerMatchResult.Progress, matcher.Feed(AltTap, 0));
        Assert.Equal(TriggerMatchResult.None, matcher.Feed(CtrlTap, 100));
        Assert.Equal(TriggerMatchResult.Progress, matcher.Feed(AltTap, 200));
    }

    [Fact]
    public void TripleTap_TriggersOnSecondAndStartsNewSequenceOnThird()
    {
        var matcher = CreateMatcher(AltTap, AltTap);

        Assert.Equal(TriggerMatchResult.Progress, matcher.Feed(AltTap, 0));
        Assert.Equal(TriggerMatchResult.Matched, matcher.Feed(AltTap, 100));
        Assert.Equal(TriggerMatchResult.Progress, matcher.Feed(AltTap, 200));
    }

    [Fact]
    public void OverlappingSequence_RecoversWhenFirstStrokeRepeats()
    {
        // 序列 A,B 收到 A,A,B 时，第二个 A 应作为新序列的第一步。
        var matcher = CreateMatcher(AltTap, F1);

        Assert.Equal(TriggerMatchResult.Progress, matcher.Feed(AltTap, 0));
        Assert.Equal(TriggerMatchResult.Progress, matcher.Feed(AltTap, 100));
        Assert.Equal(TriggerMatchResult.Matched, matcher.Feed(F1, 200));
    }

    [Fact]
    public void TwoKeySequence_MatchesInOrder()
    {
        var matcher = CreateMatcher(F1, F2);

        Assert.Equal(TriggerMatchResult.Progress, matcher.Feed(F1, 0));
        Assert.Equal(TriggerMatchResult.Matched, matcher.Feed(F2, 500));
    }

    [Fact]
    public void TwoKeySequence_WrongKey_DoesNotMatch()
    {
        var matcher = CreateMatcher(F1, F2);
        var f3 = new TriggerStroke(0x72, TriggerModifiers.None);

        Assert.Equal(TriggerMatchResult.Progress, matcher.Feed(F1, 0));
        Assert.Equal(TriggerMatchResult.None, matcher.Feed(f3, 100));
    }

    [Fact]
    public void ChordStep_RequiresExactModifiers()
    {
        var matcher = CreateMatcher(new TriggerStroke(0x4B, TriggerModifiers.Control));

        Assert.Equal(TriggerMatchResult.Matched, matcher.Feed(new TriggerStroke(0x4B, TriggerModifiers.Control), 0));
        Assert.Equal(TriggerMatchResult.None, matcher.Feed(new TriggerStroke(0x4B, TriggerModifiers.None), 100));
    }
}
