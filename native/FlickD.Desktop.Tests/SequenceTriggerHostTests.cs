using System;
using FlickD.Desktop.Presentation.Triggers;
using FlickD.Desktop.Services;
using Xunit;

namespace FlickD.Desktop.Tests;

public class SequenceTriggerHostTests
{
    private const int VkMenu = 0x12;
    private const int VkControl = 0x11;
    private const int VkF1 = 0x70;
    private const int VkF2 = 0x71;

    [Fact]
    public void DoubleAlt_TriggersBoundActionOnce()
    {
        var source = new FakeKeyboardSource();
        using var host = new SequenceTriggerHost(source, static action => action());
        Assert.True(host.TryInstall(out _));
        var fired = 0;
        host.SetBinding("main", Parse("Alt,Alt"), () => fired++);

        Tap(source, VkMenu, 0);
        Tap(source, VkMenu, 200);

        Assert.Equal(1, fired);
    }

    [Fact]
    public void ReinstallRestoresBothBindingsAfterSourceSilentlyStopsDelivering()
    {
        var source = new FakeKeyboardSource();
        using var host = new SequenceTriggerHost(source, static action => action());
        var main = 0;
        var screenshot = 0;
        const int vkLeftShift = 0xA0, vkLeftAlt = 0xA4;
        host.SetBinding("main", Parse("Shift,Shift"), () => main++);
        host.SetBinding("screenshot", Parse("Alt,Alt"), () => screenshot++);
        Assert.True(host.TryInstall(out _));

        Tap(source, vkLeftShift, 0);
        source.Stop(); // Windows may remove a hook without notifying its owner.
        Tap(source, vkLeftAlt, 30);
        Tap(source, vkLeftAlt, 60);
        Assert.True(host.IsBindingActive("screenshot"));
        Assert.Equal(0, screenshot);

        Assert.True(host.RestartIfBound(out _));
        Assert.Equal(2, source.StartCount);
        Tap(source, vkLeftShift, 100);
        Assert.Equal(0, main); // partial matches before restart are discarded
        Tap(source, vkLeftShift, 200);
        Tap(source, vkLeftAlt, 300);
        Tap(source, vkLeftAlt, 400);
        Assert.Equal(1, main);
        Assert.Equal(1, screenshot);
    }

    [Fact]
    public void ReinstallPreservesBindingsAndPauseStateEvenAfterInstallFailure()
    {
        var source = new FakeKeyboardSource();
        using var host = new SequenceTriggerHost(source, static action => action());
        host.SetBinding("main", Parse("Shift,Shift"), () => throw new InvalidOperationException());
        host.SetBinding("screenshot", Parse("Alt,Alt"), () => { });
        Assert.True(host.TryInstall(out _));
        host.SetBindingEnabled("main", false);
        source.StartError = 5;
        Assert.False(host.RestartIfBound(out var error));
        Assert.Equal(5, error);
        Assert.False(host.IsBindingActive("screenshot"));

        source.StartError = 0;
        Assert.True(host.RestartIfBound(out _));
        Assert.True(host.IsBindingActive("screenshot"));
        Assert.False(host.IsBindingActive("main"));
    }

    [Fact]
    public void TwoKeySequence_TriggersBoundAction()
    {
        var source = new FakeKeyboardSource();
        using var host = new SequenceTriggerHost(source, static action => action());
        Assert.True(host.TryInstall(out _));
        var fired = 0;
        host.SetBinding("main", Parse("F1,F2"), () => fired++);

        source.Raise(VkF1, isDown: true, 0);
        source.Raise(VkF1, isDown: false, 10);
        source.Raise(VkF2, isDown: true, 300);

        Assert.Equal(1, fired);
    }

    [Fact]
    public void DisabledBinding_DoesNotTrigger()
    {
        var source = new FakeKeyboardSource();
        using var host = new SequenceTriggerHost(source, static action => action());
        Assert.True(host.TryInstall(out _));
        var fired = 0;
        host.SetBinding("main", Parse("Alt,Alt"), () => fired++);
        host.SetBindingEnabled("main", false);

        Tap(source, VkMenu, 0);
        Tap(source, VkMenu, 200);

        Assert.Equal(0, fired);
        Assert.False(host.IsBindingActive("main"));
    }

    [Fact]
    public void SuspendedHost_DoesNotTriggerAndResumesCleanly()
    {
        var source = new FakeKeyboardSource();
        using var host = new SequenceTriggerHost(source, static action => action());
        Assert.True(host.TryInstall(out _));
        var fired = 0;
        host.SetBinding("main", Parse("Alt,Alt"), () => fired++);

        host.SetSuspended(true);
        Tap(source, VkMenu, 0);
        Tap(source, VkMenu, 200);
        Assert.Equal(0, fired);

        host.SetSuspended(false);
        Tap(source, VkMenu, 400);
        Tap(source, VkMenu, 600);
        Assert.Equal(1, fired);
    }

    [Fact]
    public void InjectedKeyEvents_AreIgnored()
    {
        var source = new FakeKeyboardSource();
        using var host = new SequenceTriggerHost(source, static action => action());
        Assert.True(host.TryInstall(out _));
        var fired = 0;
        host.SetBinding("main", Parse("Alt,Alt"), () => fired++);

        source.Raise(VkMenu, true, 0, injected: true);
        source.Raise(VkMenu, false, 10, injected: true);
        source.Raise(VkMenu, true, 200, injected: true);
        source.Raise(VkMenu, false, 210, injected: true);

        Assert.Equal(0, fired);
    }

    [Fact]
    public void UnboundAndClearedTriggers_DoNotFire()
    {
        var source = new FakeKeyboardSource();
        using var host = new SequenceTriggerHost(source, static action => action());
        Assert.True(host.TryInstall(out _));
        var fired = 0;
        host.SetBinding("main", Parse("Alt,Alt"), () => fired++);
        host.ClearBinding("main");

        Tap(source, VkMenu, 0);
        Tap(source, VkMenu, 200);

        Assert.Equal(0, fired);
    }

    [Fact]
    public void ControlTapSequence_DoesNotUseAltEvents()
    {
        var source = new FakeKeyboardSource();
        using var host = new SequenceTriggerHost(source, static action => action());
        Assert.True(host.TryInstall(out _));
        var fired = 0;
        host.SetBinding("main", Parse("Ctrl,Ctrl"), () => fired++);

        Tap(source, VkControl, 0);
        Tap(source, VkControl, 200);

        Assert.Equal(1, fired);
    }

    private static TriggerGesture Parse(string text)
    {
        Assert.True(TriggerGestureParser.TryParse(text, out var gesture));
        return gesture;
    }

    private static void Tap(FakeKeyboardSource source, int virtualKey, long timestamp)
    {
        source.Raise(virtualKey, isDown: true, timestamp);
        source.Raise(virtualKey, isDown: false, timestamp + 20);
    }

    private sealed class FakeKeyboardSource : IKeyboardEventSource
    {
        public event Action<KeyboardEvent>? KeyEvent;

        public bool Started { get; private set; }
        public int StartCount { get; private set; }
        public int StartError { get; set; }

        public bool TryStart(out int errorCode)
        {
            StartCount++;
            errorCode = StartError;
            return Started = errorCode == 0;
        }

        public void Stop() => Started = false;

        public void Dispose() => KeyEvent = null;

        public void Raise(int virtualKey, bool isDown, long timestamp, bool injected = false)
        {
            if (Started) KeyEvent?.Invoke(new KeyboardEvent(virtualKey, isDown, injected, timestamp));
        }
    }
}
