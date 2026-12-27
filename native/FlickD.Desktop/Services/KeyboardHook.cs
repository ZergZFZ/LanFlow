using System;
using System.Runtime.InteropServices;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Threading;

namespace FlickD.Desktop.Services;

public readonly record struct KeyboardEvent(int VirtualKey, bool IsDown, bool IsInjected, long TimestampMs);

/// <summary>全局键盘事件来源的抽象，便于单元测试替身。</summary>
public interface IKeyboardEventSource : IDisposable
{
    event Action<KeyboardEvent>? KeyEvent;
    bool TryStart(out int errorCode);
    void Stop();
}

/// <summary>
/// 观察型全局键盘监听（WH_KEYBOARD_LL）。
/// 只读取按键、永不吞键：回调始终 CallNextHookEx，按键照常传给前台程序。
/// 装在独立的消息线程上，避免 UI 阻塞时 Windows 超时静默移除钩子；回调内只匹配，不执行界面动作。
/// </summary>
public sealed class KeyboardHook : IKeyboardEventSource
{
    private const int WhKeyboardLl = 13;
    private const int WmKeyDown = 0x0100;
    private const int WmKeyUp = 0x0101;
    private const int WmSysKeyDown = 0x0104;
    private const int WmSysKeyUp = 0x0105;
    private const uint LlkhfInjected = 0x10;
    private const uint LlkhfLowerIlInjected = 0x02;

    private readonly LowLevelKeyboardProc _procedure;
    private Dispatcher? _dispatcher;
    private Thread? _thread;

    public KeyboardHook() => _procedure = HookCallback;

    public event Action<KeyboardEvent>? KeyEvent;

    // 生命周期由拥有快捷键的 UI 线程管理；KeyEvent 仅由钩子线程送出。
    public bool TryStart(out int errorCode)
    {
        if (_thread is { IsAlive: true })
        {
            errorCode = 0;
            return true;
        }

        var started = new TaskCompletionSource<(Dispatcher? Dispatcher, int Error)>(
            TaskCreationOptions.RunContinuationsAsynchronously);
        var thread = new Thread(() => RunMessageLoop(started))
        {
            IsBackground = true,
            Name = "FlickD keyboard hook",
        };
        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();
        var result = started.Task.GetAwaiter().GetResult();
        errorCode = result.Error;
        if (result.Dispatcher is null)
        {
            thread.Join();
            return false;
        }

        _dispatcher = result.Dispatcher;
        _thread = thread;
        return true;
    }

    private void RunMessageLoop(TaskCompletionSource<(Dispatcher?, int)> started)
    {
        IntPtr hook = IntPtr.Zero;
        try
        {
            var dispatcher = Dispatcher.CurrentDispatcher;
            hook = SetWindowsHookEx(WhKeyboardLl, _procedure, GetModuleHandle(null), 0);
            if (hook == IntPtr.Zero)
            {
                started.TrySetResult((null, Marshal.GetLastWin32Error()));
                dispatcher.InvokeShutdown();
                return;
            }

            started.TrySetResult((dispatcher, 0));
            Dispatcher.Run();
        }
        catch (Exception ex)
        {
            // 安装/消息泵异常不能终止托盘进程；安装阶段将错误交给注册调用方。
            started.TrySetResult((null, ex.HResult));
        }
        finally
        {
            if (hook != IntPtr.Zero) UnhookWindowsHookEx(hook);
        }
    }

    public void Stop()
    {
        if (_thread is not { } thread) return;
        _dispatcher?.BeginInvokeShutdown(DispatcherPriority.Send);
        thread.Join();
        _thread = null;
        _dispatcher = null;
    }

    public void Dispose()
    {
        Stop();
        KeyEvent = null;
    }

    private IntPtr HookCallback(int code, IntPtr wParam, IntPtr lParam)
    {
        if (code >= 0)
        {
            var message = wParam.ToInt32();
            if (message is WmKeyDown or WmKeyUp or WmSysKeyDown or WmSysKeyUp)
            {
                var data = Marshal.PtrToStructure<KbdLlHookStruct>(lParam);
                var injected = (data.Flags & (LlkhfInjected | LlkhfLowerIlInjected)) != 0;
                try
                {
                    KeyEvent?.Invoke(new KeyboardEvent(
                        (int)data.VirtualKeyCode,
                        message is WmKeyDown or WmSysKeyDown,
                        injected,
                        Environment.TickCount64));
                }
                catch
                {
                    // 观察型钩子不能把异常抛回系统输入链，否则会影响整个桌面输入。
                }
            }
        }

        return CallNextHookEx(IntPtr.Zero, code, wParam, lParam);
    }

    private delegate IntPtr LowLevelKeyboardProc(int code, IntPtr wParam, IntPtr lParam);

    [StructLayout(LayoutKind.Sequential)]
    private struct KbdLlHookStruct
    {
        public uint VirtualKeyCode;
        public uint ScanCode;
        public uint Flags;
        public uint Time;
        public IntPtr ExtraInfo;
    }

    [DllImport("user32.dll", SetLastError = true)]
    private static extern IntPtr SetWindowsHookEx(int idHook, LowLevelKeyboardProc callback, IntPtr module, uint threadId);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool UnhookWindowsHookEx(IntPtr hook);

    [DllImport("user32.dll")]
    private static extern IntPtr CallNextHookEx(IntPtr hook, int code, IntPtr wParam, IntPtr lParam);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern IntPtr GetModuleHandle(string? moduleName);
}
