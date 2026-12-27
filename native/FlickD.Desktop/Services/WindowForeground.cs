using System.Runtime.InteropServices;

namespace FlickD.Desktop.Services;

internal static class WindowForeground
{
    private const uint SwpNoSize = 0x0001;
    private const uint SwpNoMove = 0x0002;
    private const uint SwpNoActivate = 0x0010;
    private const uint SwpNoOwnerZOrder = 0x0200;
    private const int GwlExStyle = -20;
    private const int WsExTopmost = 0x00000008;
    private static readonly IntPtr HwndTop = IntPtr.Zero;
    private static readonly IntPtr HwndTopmost = new(-1);
    private static readonly IntPtr HwndNotTopmost = new(-2);
    private const uint ZOrderFlags = SwpNoMove | SwpNoSize | SwpNoActivate | SwpNoOwnerZOrder;

    internal static string Raise(IntPtr hwnd, Func<IntPtr> getForeground, Func<bool> activate,
        Func<string> raiseInZOrder, Action focus, Func<IntPtr, bool>? tryNativeActivate = null)
    {
        var before = getForeground();
        if (before == hwnd)
        {
            focus();
            return "already-active";
        }

        var activated = activate();
        var after = getForeground();
        if (after == hwnd)
        {
            focus();
            return "activated";
        }

        // 如果请求过程中前台已变，不再把窗口提到新前台窗口上方。
        if (before == IntPtr.Zero || after != before) return "foreground-changed";
        if (activated) return "activation-unconfirmed";
        if (tryNativeActivate is not null)
        {
            var nativeRequested = tryNativeActivate(before);
            after = getForeground();
            if (after == hwnd)
            {
                focus();
                return "native-activated";
            }
            if (after != before) return "foreground-changed";
            if (nativeRequested) return "activation-unconfirmed";
        }
        return raiseInZOrder();
    }

    internal static bool TryRaiseOwnedPopup(IntPtr owner)
    {
        if (IsWindowEnabled(owner)) return false;
        var popup = GetLastActivePopup(owner);
        if (popup == IntPtr.Zero || popup == owner || !IsWindowVisible(popup) || !IsWindowEnabled(popup)) return false;

        if (GetForeground() != popup && !SetForegroundWindow(popup)) SetZOrder(popup, HwndTop);
        return true;
    }

    internal static bool IsEnabled(IntPtr hwnd) => hwnd != IntPtr.Zero && IsWindowEnabled(hwnd);

    internal static IntPtr GetForeground() => GetForegroundWindow();

    // 只尝试系统公开的前台申请，不合并外部线程的输入队列；AttachThreadInput 会重置键状态。
    internal static bool TryActivate(IntPtr hwnd, IntPtr expectedForeground) =>
        hwnd != IntPtr.Zero && GetForegroundWindow() == expectedForeground && SetForegroundWindow(hwnd);

    internal static int GetPointerButtons() =>
        ((GetAsyncKeyState(0x01) & 0x8000) != 0 ? 1 : 0) |
        ((GetAsyncKeyState(0x02) & 0x8000) != 0 ? 2 : 0) |
        ((GetAsyncKeyState(0x04) & 0x8000) != 0 ? 4 : 0);

    internal static bool IsPointerOutside(IntPtr hwnd) =>
        GetCursorPos(out var point) && GetAncestor(WindowFromPoint(point), 2 /* GA_ROOT */) != hwnd;

    [StructLayout(LayoutKind.Sequential)]
    private struct ScreenPoint { public int X; public int Y; }

    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern short GetAsyncKeyState(int virtualKey);

    [DllImport("user32.dll", ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetCursorPos(out ScreenPoint point);

    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern IntPtr WindowFromPoint(ScreenPoint point);

    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern IntPtr GetAncestor(IntPtr hwnd, uint flags);

    internal static string RaiseInZOrder(IntPtr hwnd, bool wpfTopmost)
    {
        var alreadyTopmost = wpfTopmost || (GetWindowLong(hwnd, GwlExStyle) & WsExTopmost) != 0;
        return PromoteOnce(alreadyTopmost,
            () => SetZOrder(hwnd, HwndTop),
            () => SetZOrder(hwnd, HwndTopmost),
            () => SetZOrder(hwnd, HwndNotTopmost));
    }

    internal static string PromoteOnce(bool alreadyTopmost, Func<bool> raiseExisting,
        Func<bool> promote, Func<bool> restore)
    {
        if (alreadyTopmost) return raiseExisting() ? "topmost-raised" : "topmost-raise-failed";

        // HWND_TOP|NOACTIVATE 可能仍无法越过当前活跃的普通窗口。同步跨越置顶带后立刻回到普通带顶部；
        // 不改 WPF 的 Topmost 属性，不合成按键，也不在稍后再次提升或激活。
        bool promoted = false, restored = false;
        try { promoted = promote(); }
        finally { if (promoted) restored = restore(); }

        if (!promoted) return raiseExisting() ? "promotion-failed-top-raised" : "promotion-failed";
        return restored ? "z-order-raised" : "z-order-restore-failed";
    }

    private static bool SetZOrder(IntPtr hwnd, IntPtr insertAfter) =>
        SetWindowPos(hwnd, insertAfter, 0, 0, 0, 0, ZOrderFlags);

    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern IntPtr GetForegroundWindow();

    [DllImport("user32.dll", ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetForegroundWindow(IntPtr hwnd);

    [DllImport("user32.dll", ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetWindowPos(IntPtr hwnd, IntPtr insertAfter, int x, int y, int width, int height, uint flags);

    [DllImport("user32.dll", EntryPoint = "GetWindowLongW", ExactSpelling = true)]
    private static extern int GetWindowLong(IntPtr hwnd, int index);

    [DllImport("user32.dll", ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool IsWindowEnabled(IntPtr hwnd);

    [DllImport("user32.dll", ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool IsWindowVisible(IntPtr hwnd);

    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern IntPtr GetLastActivePopup(IntPtr hwnd);
}
