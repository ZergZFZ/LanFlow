using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Input;
using System.Windows.Interop;

namespace FlickD.Desktop.Services;

/// <summary>
/// 热键注册失败的类别：决定该失败是否值得后台重试。
/// </summary>
public enum HotkeyRegistrationFailure
{
    None,
    Win32,
    SourceNotReady,
    InvalidHotkey,
    Paused,
    /// <summary>按键序列需要全局键盘监听，安装失败时无法注册；重试无意义。</summary>
    HookUnavailable,
}

public sealed class HotkeyService : IDisposable
{
    private const int WmHotkey = 0x0312;
    private const uint ModAlt = 0x0001;
    private const uint ModControl = 0x0002;
    private const uint ModShift = 0x0004;
    private const uint ModWin = 0x0008;

    // RegisterHotKey 失败错误码：组合键已被当前进程的其他线程或其他进程占用。
    // 这是唯一值得无限重试的失败原因——冲突方释放后即可注册成功。
    public const int ErrorHotkeyAlreadyRegistered = 1409;

    private readonly int _hotkeyId;
    private HwndSource? _source;
    private HwndSource? _registeredSource;
    private Action? _onTriggered;
    private uint _modifiers;
    private uint _virtualKey;
    private bool _isRegistered;
    private bool _hookAdded;
    private bool _isPaused;
    private int _lastErrorCode;
    private HotkeyRegistrationFailure _failureKind;

    /// <summary>创建一个全局热键注册器。同一窗口可注册多个实例，每个实例需使用不同的 hotkeyId（如主窗=1，截图=2）。</summary>
    public HotkeyService(int hotkeyId = 1)
    {
        _hotkeyId = hotkeyId;
    }

    public bool IsRegistered => _isRegistered;

    // 最近一次 RegisterHotKey/UnregisterHotKey 的 Win32 错误码（GetLastError）。
    // 0 表示最近一次调用成功或尚未调用；供诊断“开机自启注册失败”使用。
    public int LastErrorCode => _lastErrorCode;

    /// <summary>
    /// 用户通过托盘“暂停全局快捷键”后为 true：重试循环必须尊重暂停状态，不能自动恢复。
    /// </summary>
    public bool IsPaused => _isPaused;

    /// <summary>
    /// 最近一次 Register 的失败类别（成功时为 None）。
    /// </summary>
    public HotkeyRegistrationFailure LastFailureKind => _failureKind;

    /// <summary>
    /// 只准备窗口源与消息钩子，不注册系统热键。供序列触发切回组合键时，
    /// 让 TryRegister 在没有历史注册的情况下也能直接使用。
    /// </summary>
    public bool Attach(Window window)
    {
        // 静默启动（EnsureHandle 且窗口未显示）时 PresentationSource.FromVisual 长期为 null，
        // 但句柄已存在，HwndSource.FromHwnd 可立即取到源；两者互补才能覆盖所有启动路径。
        var source = PresentationSource.FromVisual(window) as HwndSource
                     ?? HwndSource.FromHwnd(new WindowInteropHelper(window).Handle);
        if (source is null)
        {
            _failureKind = HotkeyRegistrationFailure.SourceNotReady;
            return false;
        }

        // 窗口句柄被重建（例如关闭后重新显示）时，旧注册随旧句柄一并销毁，必须重新注册。
        if (!ReferenceEquals(source, _registeredSource))
        {
            _isRegistered = false;
            _registeredSource = source;
            _hookAdded = false;
        }

        // 钩子只挂一次：反复 Register（重试、窗口重建）不能叠加多个 WindowProcedure。
        if (!_hookAdded)
        {
            source.AddHook(WindowProcedure);
            _hookAdded = true;
        }

        _source = source;
        return true;
    }

    public bool Register(Window window, Action onTriggered, string hotkey = "Alt+Space")
    {
        if (!Attach(window)) return false;

        if (!TryParse(hotkey, out var modifiers, out var virtualKey))
        {
            _failureKind = HotkeyRegistrationFailure.InvalidHotkey;
            return false;
        }

        _onTriggered = onTriggered;

        if (_isPaused)
        {
            _failureKind = HotkeyRegistrationFailure.Paused;
            return false;
        }

        // 同一句柄、同一组合键已注册成功时幂等返回，避免重复 RegisterHotKey 触发 1409。
        if (_isRegistered && modifiers == _modifiers && virtualKey == _virtualKey)
        {
            _failureKind = HotkeyRegistrationFailure.None;
            return true;
        }

        var oldModifiers = _modifiers;
        var oldVirtualKey = _virtualKey;
        var hadOldRegistration = _isRegistered;
        if (hadOldRegistration) UnregisterHotKey(_source!.Handle, _hotkeyId);

        _failureKind = HotkeyRegistrationFailure.Win32;
        if (TryRegisterHotKey(_source!.Handle, _hotkeyId, modifiers, virtualKey))
        {
            _modifiers = modifiers;
            _virtualKey = virtualKey;
            _isRegistered = true;
            _failureKind = HotkeyRegistrationFailure.None;
            return true;
        }

        // 注册失败时尽量恢复旧组合键，避免“改键失败后连旧键也失效”。
        _isRegistered = hadOldRegistration && TryRegisterHotKey(_source!.Handle, _hotkeyId, oldModifiers, oldVirtualKey);
        _modifiers = oldModifiers;
        _virtualKey = oldVirtualKey;
        if (_isRegistered)
        {
            _failureKind = HotkeyRegistrationFailure.None;
        }

        return false;
    }

    public bool TryRegister(string hotkey)
    {
        if (_source is null || !TryParse(hotkey, out var modifiers, out var virtualKey)) return false;
        if (_isRegistered && modifiers == _modifiers && virtualKey == _virtualKey) return true;

        var oldModifiers = _modifiers;
        var oldVirtualKey = _virtualKey;
        var hadOldRegistration = _isRegistered;
        if (hadOldRegistration) UnregisterHotKey(_source.Handle, _hotkeyId);

        _failureKind = HotkeyRegistrationFailure.Win32;
        if (TryRegisterHotKey(_source.Handle, _hotkeyId, modifiers, virtualKey))
        {
            _modifiers = modifiers;
            _virtualKey = virtualKey;
            _isRegistered = true;
            // 设置里显式更换快捷键视为“启用”动作，清除托盘暂停状态。
            _isPaused = false;
            _failureKind = HotkeyRegistrationFailure.None;
            return true;
        }

        _isRegistered = hadOldRegistration && TryRegisterHotKey(_source.Handle, _hotkeyId, oldModifiers, oldVirtualKey);
        _modifiers = oldModifiers;
        _virtualKey = oldVirtualKey;
        if (_isRegistered)
        {
            _failureKind = HotkeyRegistrationFailure.None;
        }

        return false;
    }

    public bool IsEnabled => _isRegistered;

    /// <summary>
    /// 只注销系统热键、保留窗口源与钩子，供切换到按键序列时使用；
    /// 与 SetEnabled(false) 不同，不会把实例标记为“用户暂停”。
    /// </summary>
    public void ReleaseRegistration()
    {
        if (_source is not null && _isRegistered)
        {
            TryUnregisterHotKey(_source.Handle, _hotkeyId);
        }

        _isRegistered = false;
    }

    // 暂停/恢复全局快捷键：暂停时不影响窗口与托盘其他功能。
    public bool SetEnabled(bool enabled)
    {
        if (_source is null)
        {
            return false;
        }

        if (enabled)
        {
            _isPaused = false;
            if (_isRegistered)
            {
                _failureKind = HotkeyRegistrationFailure.None;
                return true;
            }

            _failureKind = HotkeyRegistrationFailure.Win32;
            _isRegistered = TryRegisterHotKey(_source.Handle, _hotkeyId, _modifiers, _virtualKey);
            if (_isRegistered)
            {
                _failureKind = HotkeyRegistrationFailure.None;
            }

            return _isRegistered;
        }

        _isPaused = true;
        if (_isRegistered)
        {
            TryUnregisterHotKey(_source.Handle, _hotkeyId);
        }

        _isRegistered = false;
        return true;
    }

    private static bool TryParse(string value, out uint modifiers, out uint virtualKey)
    {
        modifiers = 0;
        virtualKey = 0;
        if (string.IsNullOrWhiteSpace(value)) return false;
        var tokens = value.Split('+', StringSplitOptions.TrimEntries | StringSplitOptions.RemoveEmptyEntries);
        if (tokens.Length < 2) return false;

        foreach (var token in tokens[..^1])
        {
            if (token.Equals("Ctrl", StringComparison.OrdinalIgnoreCase) || token.Equals("Control", StringComparison.OrdinalIgnoreCase)) modifiers |= ModControl;
            else if (token.Equals("Alt", StringComparison.OrdinalIgnoreCase)) modifiers |= ModAlt;
            else if (token.Equals("Shift", StringComparison.OrdinalIgnoreCase)) modifiers |= ModShift;
            else if (token.Equals("Win", StringComparison.OrdinalIgnoreCase) || token.Equals("Windows", StringComparison.OrdinalIgnoreCase)) modifiers |= ModWin;
            else return false;
        }

        if (modifiers == 0 || !Enum.TryParse<Key>(tokens[^1], ignoreCase: true, out var key)) return false;
        virtualKey = (uint)KeyInterop.VirtualKeyFromKey(key);
        return virtualKey != 0;
    }

    public void Dispose()
    {
        if (_source is null) return;
        if (_isRegistered) TryUnregisterHotKey(_source.Handle, _hotkeyId);
        if (_hookAdded) _source.RemoveHook(WindowProcedure);
        _source = null;
        _registeredSource = null;
        _onTriggered = null;
        _isRegistered = false;
        _isPaused = false;
        _hookAdded = false;
    }

    private IntPtr WindowProcedure(IntPtr hwnd, int message, IntPtr wParam, IntPtr lParam, ref bool handled)
    {
        if (message != WmHotkey || wParam.ToInt32() != _hotkeyId) return IntPtr.Zero;
        _onTriggered?.Invoke();
        handled = true;
        return IntPtr.Zero;
    }

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool RegisterHotKey(IntPtr hWnd, int id, uint fsModifiers, uint vk);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool UnregisterHotKey(IntPtr hWnd, int id);

    private bool TryRegisterHotKey(IntPtr hwnd, int id, uint modifiers, uint virtualKey)
    {
        _lastErrorCode = 0;
        var result = RegisterHotKey(hwnd, id, modifiers, virtualKey);
        if (!result)
        {
            _lastErrorCode = Marshal.GetLastWin32Error();
        }

        return result;
    }

    private void TryUnregisterHotKey(IntPtr hwnd, int id)
    {
        _lastErrorCode = 0;
        if (!UnregisterHotKey(hwnd, id))
        {
            _lastErrorCode = Marshal.GetLastWin32Error();
        }
    }
}
