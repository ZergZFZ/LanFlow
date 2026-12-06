using System;
using System.Runtime.InteropServices;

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
/// 必须在带消息循环的线程（UI 线程）安装；回调内只做匹配与派发，动作由调用方异步执行。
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

    // 钩子回调是静态方法，同一进程只允许一个观察者，正好与 SequenceTriggerHost 的单例用法一致。
    private static KeyboardHook? _active;
    private static LowLevelKeyboardProc? _procedure;
    private IntPtr _hook;

    public event Action<KeyboardEvent>? KeyEvent;

    public bool TryStart(out int errorCode)
    {
        if (_hook != IntPtr.Zero)
        {
            errorCode = 0;
            return true;
        }

        _procedure ??= HookCallback;
        _active = this;
        _hook = SetWindowsHookEx(WhKeyboardLl, _procedure, GetModuleHandle(null), 0);
        if (_hook == IntPtr.Zero)
        {
            errorCode = Marshal.GetLastWin32Error();
            _active = null;
            return false;
        }

        errorCode = 0;
        return true;
    }

    public void Stop()
    {
        if (_hook == IntPtr.Zero) return;
        UnhookWindowsHookEx(_hook);
        _hook = IntPtr.Zero;
        if (ReferenceEquals(_active, this)) _active = null;
    }

    public void Dispose()
    {
        Stop();
        KeyEvent = null;
    }

    private static IntPtr HookCallback(int code, IntPtr wParam, IntPtr lParam)
    {
        if (code >= 0 && _active is { } hook)
        {
            var message = wParam.ToInt32();
            if (message is WmKeyDown or WmKeyUp or WmSysKeyDown or WmSysKeyUp)
            {
                var data = Marshal.PtrToStructure<KbdLlHookStruct>(lParam);
                var injected = (data.Flags & (LlkhfInjected | LlkhfLowerIlInjected)) != 0;
                try
                {
                    hook.KeyEvent?.Invoke(new KeyboardEvent(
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
