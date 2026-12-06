using System;
using System.Linq;
using FlickD.Desktop.Presentation.Triggers;
using Xunit;

namespace FlickD.Desktop.Tests;

public class TriggerGestureTests
{
    [Theory]
    [InlineData("Alt+Space", "Alt+Space", "Alt+Space", true)]
    [InlineData("alt+space", "Alt+Space", "Alt+Space", true)]
    [InlineData("Alt,Alt", "Alt,Alt", "双击 Alt", false)]
    [InlineData("Ctrl,Ctrl", "Ctrl,Ctrl", "双击 Ctrl", false)]
    [InlineData("Ctrl+Alt,Ctrl+Alt", "Ctrl+Alt,Ctrl+Alt", "双击 Ctrl+Alt", false)]
    [InlineData("F1,F2", "F1,F2", "F1 → F2", false)]
    [InlineData("Ctrl+K,Ctrl+C", "Ctrl+K,Ctrl+C", "Ctrl+K → Ctrl+C", false)]
    public void TryParse_ProducesCanonicalStorageAndDisplay(
        string input,
        string expectedStorage,
        string expectedDisplay,
        bool expectedLegacyChord)
    {
        Assert.True(TriggerGestureParser.TryParse(input, out var gesture));

        Assert.Equal(expectedStorage, gesture.Storage);
        Assert.Equal(expectedDisplay, gesture.Display);
        Assert.Equal(expectedLegacyChord, gesture.IsLegacyChord);
    }

    [Theory]
    [InlineData("")]
    [InlineData(" ")]
    [InlineData("Alt")]
    [InlineData("Ctrl+Alt")]
    [InlineData("F1")]
    [InlineData("Win")]
    [InlineData("F1,F2,F3,F4,F5")]
    [InlineData("Ctrl+NotAKey")]
    public void TryParse_RejectsUnusableGestures(string input)
    {
        Assert.False(TriggerGestureParser.TryParse(input, out _));
    }

    [Fact]
    public void TryParse_AcceptsLegacyOemAliasAndRoundTripsFullName()
    {
        Assert.True(TriggerGestureParser.TryParse("Ctrl+Plus", out var gesture));
        Assert.Equal("Ctrl+OemPlus", gesture.Storage);

        Assert.True(TriggerGestureParser.TryParse(gesture.Storage, out var roundTripped));
        Assert.Equal(gesture.Storage, roundTripped.Storage);
    }

    [Fact]
    public void Storage_RoundTripsForEveryAcceptedShape()
    {
        foreach (var input in new[] { "Alt+Space", "Alt,Alt", "Ctrl+Shift,F1", "F1,F2" })
        {
            Assert.True(TriggerGestureParser.TryParse(input, out var first));
            Assert.True(TriggerGestureParser.TryParse(first.Storage, out var second));
            Assert.Equal(first.Storage, second.Storage);
        }
    }

    [Fact]
    public void Describe_FallsBackToRawTextWhenInvalid()
    {
        Assert.Equal("not a trigger", TriggerGestureText.Describe("not a trigger"));
        Assert.Equal("双击 Alt", TriggerGestureText.Describe("Alt,Alt"));
    }

    [Fact]
    public void IsSameAs_ComparesCanonicalStorageIgnoringCase()
    {
        Assert.True(TriggerGestureParser.TryParse("alt,alt", out var left));
        Assert.True(TriggerGestureParser.TryParse("ALT,ALT", out var right));

        Assert.True(left.IsSameAs(right));
    }

    [Fact]
    public void TryCreate_RejectsTooManyStrokes()
    {
        var strokes = Enumerable.Range(0, TriggerGesture.MaxStrokes + 1)
            .Select(_ => new TriggerStroke(0x70, TriggerModifiers.None))
            .ToArray();

        Assert.False(TriggerGestureParser.TryCreate(strokes, out _));
    }
}
