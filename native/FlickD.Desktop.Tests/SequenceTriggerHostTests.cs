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

        public bool TryStart(out int errorCode)
        {
            Started = true;
            errorCode = 0;
            return true;
        }

        public void Stop() => Started = false;

        public void Dispose() => KeyEvent = null;

        public void Raise(int virtualKey, bool isDown, long timestamp, bool injected = false) =>
            KeyEvent?.Invoke(new KeyboardEvent(virtualKey, isDown, injected, timestamp));
    }
}
