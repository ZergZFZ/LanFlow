using System;
using System.Collections.Generic;
using FlickD.Desktop.Services;
using Xunit;

namespace FlickD.Desktop.Tests;

public class WindowForegroundTests
{
    [Theory]
    // Already foreground, normal activation, foreground denied, and focus switched away during activation.
    [InlineData(1, true, 1, 0, 0, 1, "already-active")]
    [InlineData(2, true, 1, 1, 0, 1, "activated")]
    [InlineData(2, false, 2, 1, 1, 0, "z-order-raised")]
    [InlineData(2, true, 2, 1, 0, 0, "activation-unconfirmed")]
    [InlineData(2, false, 3, 1, 0, 0, "foreground-changed")]
    public void RaiseOnlyFocusesTheActualForegroundWindow(int initiallyForeground, bool activationResult,
        int finallyForeground, int expectedActivations, int expectedRaises, int expectedFocuses, string expected)
    {
        int checks = 0, activations = 0, raises = 0, focuses = 0;
        var result = WindowForeground.Raise(new IntPtr(1),
            () => new IntPtr(checks++ == 0 ? initiallyForeground : finallyForeground),
            () => { activations++; return activationResult; },
            () => { raises++; return "z-order-raised"; },
            () => focuses++);

        Assert.Equal(expectedActivations, activations);
        Assert.Equal(expectedRaises, raises);
        Assert.Equal(expectedFocuses, focuses);
        Assert.Equal(expected, result);
    }

    [Theory]
    [InlineData(true, true, true, "top", "topmost-raised")]
    [InlineData(false, true, true, "promote;restore", "z-order-raised")]
    [InlineData(false, true, false, "promote;restore", "z-order-restore-failed")]
    [InlineData(false, false, false, "promote;top", "promotion-failed-top-raised")]
    public void PromotionAlwaysPreservesOrRestoresTheWindowBand(bool alreadyTopmost, bool promote, bool restore,
        string expectedOrder, string expectedResult)
    {
        var calls = new List<string>();
        var result = WindowForeground.PromoteOnce(alreadyTopmost,
            () => { calls.Add("top"); return true; },
            () => { calls.Add("promote"); return promote; },
            () => { calls.Add("restore"); return restore; });
        Assert.Equal(expectedOrder, string.Join(';', calls));
        Assert.Equal(expectedResult, result);
    }

    [Theory]
    [InlineData(1, "native-activated", true, false)]
    [InlineData(2, "z-order-raised", false, true)]
    [InlineData(3, "foreground-changed", false, false)]
    public void NativeAttemptRunsOnceAndOnlyFocusesWhenConfirmed(int afterNative, string expected, bool focus, bool raise)
    {
        int foreground = 2, requests = 0;
        bool focused = false, raised = false;
        var result = WindowForeground.Raise(new IntPtr(1), () => new IntPtr(foreground), () => false,
            () => { raised = true; return "z-order-raised"; }, () => focused = true,
            previous =>
            {
                Assert.Equal(new IntPtr(2), previous);
                requests++;
                foreground = afterNative;
                return afterNative == 1;
            });
        Assert.Equal(1, requests);
        Assert.Equal(expected, result);
        Assert.Equal(focus, focused);
        Assert.Equal(raise, raised);
    }
}
