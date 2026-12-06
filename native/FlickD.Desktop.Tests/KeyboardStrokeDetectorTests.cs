using FlickD.Desktop.Presentation.Triggers;
using Xunit;

namespace FlickD.Desktop.Tests;

public class KeyboardStrokeDetectorTests
{
    private const int VkControl = 0x11;
    private const int VkMenu = 0x12;
    private const int VkShift = 0x10;
    private const int VkLWin = 0x5B;
    private const int VkF1 = 0x70;

    [Fact]
    public void SingleModifierTap_EmitsOnRelease()
    {
        var detector = new KeyboardStrokeDetector();

        Assert.Null(detector.Process(VkControl, isDown: true));

        var stroke = detector.Process(VkControl, isDown: false);

        Assert.Equal(new TriggerStroke(0, TriggerModifiers.Control), stroke);
    }

    [Fact]
    public void ModifierChordTap_EmitsCombinedModifiersOnLastRelease()
    {
        var detector = new KeyboardStrokeDetector();

        Assert.Null(detector.Process(VkControl, true));
        Assert.Null(detector.Process(VkShift, true));
        Assert.Null(detector.Process(VkShift, false));

        var stroke = detector.Process(VkControl, false);

        Assert.Equal(new TriggerStroke(0, TriggerModifiers.Control | TriggerModifiers.Shift), stroke);
    }

    [Fact]
    public void ChordWithRegularKey_EmitsOnKeyDownAndNoTapOnModifierRelease()
    {
        var detector = new KeyboardStrokeDetector();

        Assert.Null(detector.Process(VkControl, true));
        Assert.Equal(new TriggerStroke(VkF1, TriggerModifiers.Control), detector.Process(VkF1, true));
        Assert.Null(detector.Process(VkF1, false));
        Assert.Null(detector.Process(VkControl, false));
    }

    [Fact]
    public void AltTab_DoesNotEmitModifierTap()
    {
        var detector = new KeyboardStrokeDetector();
        const int vkTab = 0x09;

        Assert.Null(detector.Process(VkMenu, true));
        Assert.NotNull(detector.Process(vkTab, true));
        Assert.Null(detector.Process(vkTab, false));
        Assert.Null(detector.Process(VkMenu, false));
    }

    [Fact]
    public void RepeatedModifierDown_IsIgnoredUntilRelease()
    {
        var detector = new KeyboardStrokeDetector();

        Assert.Null(detector.Process(VkControl, true));
        Assert.Null(detector.Process(VkControl, true));

        Assert.Equal(new TriggerStroke(0, TriggerModifiers.Control), detector.Process(VkControl, false));
        Assert.Null(detector.Process(VkControl, false));
    }

    [Fact]
    public void BareKeyDown_EmitsStrokeWithNoModifiers()
    {
        var detector = new KeyboardStrokeDetector();

        Assert.Equal(new TriggerStroke(VkF1, TriggerModifiers.None), detector.Process(VkF1, true));
        Assert.Null(detector.Process(VkF1, false));
    }

    [Fact]
    public void WinTapIsReportedSoParserCanRejectIt()
    {
        var detector = new KeyboardStrokeDetector();

        Assert.Null(detector.Process(VkLWin, true));
        Assert.Equal(new TriggerStroke(0, TriggerModifiers.Windows), detector.Process(VkLWin, false));
    }

    [Fact]
    public void Reset_DropsPendingModifierSession()
    {
        var detector = new KeyboardStrokeDetector();
        Assert.Null(detector.Process(VkControl, true));

        detector.Reset();

        Assert.Null(detector.Process(VkControl, false));
    }
}
