using System.Collections.Specialized;
using System.IO;
using System.Threading;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Threading;
using System.Threading.Tasks;
using Microsoft.Win32;
using FlickD.Desktop.Controls;
using FlickD.Desktop.Diagnostics;
using FlickD.Desktop.Presentation;
using FlickD.Desktop.Presentation.Triggers;
using FlickD.Core.Workspace;
using FlickD.Desktop.Views;
using FlickD.Desktop.Models;
using FlickD.Desktop.Services;
using FlickD.Desktop.ViewModels;

namespace FlickD.Desktop;

public partial class MainWindow : System.Windows.Window
{
    private const double DragAutoScrollEdge = 32;
    private const double DragAutoScrollStep = 16;

    private readonly MainViewModel _viewModel;
    private readonly LauncherService _launcherService = new();
    private readonly SequenceTriggerHost _sequenceTriggerHost;
    private readonly TriggerService _hotkeyService;
    private readonly TriggerService _screenshotHotkeyService;
    private ScreenshotCropWindow? _cropWindow;
    private readonly StartupService _startupService = new();
    private readonly IIconService _iconService = new ShellIconService();
    private readonly ViewportIconCoordinator _iconCoordinator;
    private readonly GroupSwitchCoordinator _groupSwitchCoordinator;
    private readonly UiPerformanceTrace _uiPerformanceTrace = new();
    private readonly ThemeResourceUpdater _themeResourceUpdater = new();
    private readonly WindowAppearanceController _windowAppearanceController = new();
    private readonly AnimationPreferenceService _animationPreferenceService = new();
    private readonly SystemThemeWatcher _systemThemeWatcher = new();
    private readonly ContentTransitionController _contentTransitionController = new();
    private readonly MainWindowSettingsCoordinator _settingsCoordinator;
    private readonly SettingsWindowPlacement _settingsPlacement;
    private SettingsWindow? _settingsWindow;
    private readonly LauncherDragDropCoordinator _dragDropCoordinator;
    private readonly ShortcutService _shortcutService = new();
    private readonly ImportManifestService _importManifestService;
    private bool _isEditMode;
    private bool _isModalOperationActive;
    private long _latestGroupSwitchGeneration;
    private readonly Dictionary<(string GroupId, string LayoutMode), ViewStateSnapshot> _viewStateSnapshots = [];
    private VirtualizingWrapPanel? _wrapPanel;
    private ScrollViewer? _itemScrollViewer;
    private bool _isClosed;
    private CancellationTokenSource? _contentTransitionCancellation;
    private System.Windows.Threading.DispatcherTimer? _hotkeyRetryTimer;
    private int _hotkeyRetryAttempts;
    private bool _hotkeyFailureNotified;
    private CancellationTokenSource? _workingSetReclaimDebounce;
    private string _activeLayoutMode = "tile";
    private string? _lastSelectedItemId;
    private string? _configLoadWarning;
    private bool _configLoadWarningShown;
    private Task<string?>? _legacyShortcutScan;
    private bool _legacyShortcutNoticeShown;
    private int _realizationGeneration;
    private sealed record ViewStateSnapshot(
        string? SelectedItemId,
        string? FocusedItemId,
        double VerticalOffset);

    public static readonly DependencyProperty IsEditModeProperty =
        DependencyProperty.Register(
            nameof(IsEditMode),
            typeof(bool),
            typeof(MainWindow),
            new PropertyMetadata(false));

    public bool IsEditMode
    {
        get => (bool)GetValue(IsEditModeProperty);
        set => SetValue(IsEditModeProperty, value);
    }

    public string CurrentHotkey => TriggerGestureText.Describe(_viewModel.Settings.Hotkey);

    private int _openContextMenus;
    private bool _isContextMenuActivationPending;
    private Point _dragStartPoint;
    private LauncherItem? _draggedItem;
    private Popup? _dragGhost;

    public MainWindow()
        : this(new ConfigLocationService().Resolve())
    {
    }

    internal MainWindow(ConfigLocationResolution configLocation)
    {
        ArgumentNullException.ThrowIfNull(configLocation);
        InitializeComponent();
        _sequenceTriggerHost = new SequenceTriggerHost(
            new KeyboardHook(),
            action => Dispatcher.BeginInvoke(DispatcherPriority.Normal, action));
        _hotkeyService = new TriggerService(hotkeyId: 1, _sequenceTriggerHost, "main");
        _screenshotHotkeyService = new TriggerService(hotkeyId: 2, _sequenceTriggerHost, "screenshot");
        var configStore = CreateConfigStore(configLocation);
        _viewModel = new MainViewModel(configStore);
        App.WriteDiagnosticLog($"startup:viewmodel-ready;groups={_viewModel.Config.Groups.Count};selected={_viewModel.SelectedGroup?.Id ?? "none"};visible={_viewModel.VisibleItems.Count};warning={configStore.LastLoadWarning ?? "none"}");
        // 2.0.0 改名迁移：旧版 Run 值名 LanFlow 需改写为 FlickD，否则开机自启失效。
        // 放在排序之前，保证迁移后的新值也能参与排序。
        _startupService.MigrateLegacyRunValue();
        // 开机启动时把 Run 值排到最前，避免每次开机最后启动；幂等，已在最前时不写注册表。
        if (_viewModel.Settings.StartWithWindows)
        {
            _startupService.EnsureRunValueOrdered();
        }

        _configLoadWarning = configStore.LastLoadWarning;
        _importManifestService = new ImportManifestService(_shortcutService);
        _iconCoordinator = new ViewportIconCoordinator(_iconService);
        _groupSwitchCoordinator = new GroupSwitchCoordinator(
            new DispatcherTimerScheduler(Dispatcher),
            TimeSpan.FromMilliseconds(_viewModel.Settings.GroupHoverDelayMs));
        _dragDropCoordinator = new LauncherDragDropCoordinator(
            _viewModel.RefreshVisibleItems,
            _viewModel.Save,
            status => _viewModel.StatusText = status);
        _settingsCoordinator = new MainWindowSettingsCoordinator(
            _themeResourceUpdater,
            _windowAppearanceController,
            Application.Current?.Resources ?? Resources,
            this,
            SurfaceRoot,
            ContentRoot,
            ApplyWorkingAppearanceSettings,
            PersistAppearanceSettings,
            ApplyLayoutSettings,
            ApplyNavigationSettings,
            ApplyAnimationSettings,
            ApplyIconSizeSettings);
        _groupSwitchCoordinator.SelectedGroupId = _viewModel.SelectedGroup?.Id;
        _groupSwitchCoordinator.SwitchRequested += GroupSwitchCoordinator_SwitchRequested;
        _animationPreferenceService.PreferenceChanged += AnimationPreferenceService_PreferenceChanged;
        _systemThemeWatcher.AppsLightThemeChanged += OnSystemAppsThemeChanged;
        DataContext = _viewModel;
        InitializePanel();
        ((INotifyCollectionChanged)_viewModel.VisibleItems).CollectionChanged += VisibleItems_CollectionChanged;
        _activeLayoutMode = NormalizeLayoutMode(_viewModel.Settings.LayoutMode);
        ItemList.Loaded += (_, _) =>
        {
            AttachVirtualizingPanel();
            ScheduleInitialItemRealization();
            App.WriteDiagnosticLog($"startup:item-list-loaded;items={ItemList.Items.Count};status={ItemList.ItemContainerGenerator.Status}");
        };
        ItemList.SizeChanged += ItemList_SizeChanged;
        _settingsCoordinator.Restore(_viewModel.Settings);

        _settingsPlacement = new SettingsWindowPlacement(new MonitorWorkAreaProvider());

        IsVisibleChanged += (_, _) =>
        {
            if (IsVisible)
            {
                ShowConfigLoadWarningOnce();
                _ = ShowLegacyShortcutNoticeOnceAsync();
                _ = LoadVisibleIconsAsync();
                ScheduleInitialItemRealization();
            }
            else
            {
                _realizationGeneration++;
                _iconCoordinator.CancelPending();
            }
        };
        RefreshEmptyState();

        SourceInitialized += (_, _) =>
        {
            if (HwndSource.FromHwnd(new WindowInteropHelper(this).Handle) is { } hwndSource)
            {
                hwndSource.AddHook(WndProc);
            }

            _windowAppearanceController.EnableNativeShadow(this);

            RegisterHotkeyWithRetry();

            RegisterScreenshotHotkey();
        };
        SystemEvents.SessionSwitch += OnSessionSwitch;
        SystemEvents.PowerModeChanged += OnPowerModeChanged;
        Closed += MainWindow_Closed;
    }

    private bool RegisterScreenshotHotkey()
    {
        if (_screenshotHotkeyService.Register(this, ShowScreenshotCrop, _viewModel.Settings.ScreenshotHotkey))
        {
            LogHotkeyDiagnostic("screenshot-registered");
            return true;
        }

        LogHotkeyDiagnostic($"screenshot-register-failed:kind={_screenshotHotkeyService.LastFailureKind}:error={_screenshotHotkeyService.LastErrorCode}");
        _viewModel.StatusText = $"截图快捷键 {TriggerGestureText.Describe(_viewModel.Settings.ScreenshotHotkey)} 注册失败";
        return false;
    }

    // 开机自启阶段系统可能尚未就绪或热键被临时占用，注册失败后延迟重试；
    // 被占用（1409）时无限退避重试直到成功，避免“重启后快捷键无效、手动重启才恢复”。
    private void RegisterHotkeyWithRetry()
    {
        if (_hotkeyService.Register(this, ShowFromHotkey, _viewModel.Settings.Hotkey))
        {
            LogHotkeyDiagnostic("registered");
            OnHotkeyRegistrationRecovered();
            return;
        }

        LogHotkeyDiagnostic(
            "register-failed:kind=" + _hotkeyService.LastFailureKind +
            ":error=" + _hotkeyService.LastErrorCode);
        _hotkeyRetryAttempts = 0;
        ScheduleHotkeyRetry();
    }

    private void ScheduleHotkeyRetry()
    {
        if (_isClosed || _hotkeyService.IsPaused)
        {
            return;
        }

        // 只有“被占用”(1409)或“窗口源未就绪”值得持续重试；
        // 其他错误（配置/暂停）重试无意义，提示一次即止。
        if (!HotkeyRetryPolicy.IsRetryableFailure(
                _hotkeyService.LastFailureKind,
                _hotkeyService.LastErrorCode))
        {
            NotifyHotkeyRegistrationFailed(retryable: false);
            return;
        }

        var delay = HotkeyRetryPolicy.NextDelayAfterFailure(_hotkeyRetryAttempts);
        _hotkeyRetryAttempts++;

        _hotkeyRetryTimer?.Stop();
        _hotkeyRetryTimer = new System.Windows.Threading.DispatcherTimer
        {
            Interval = delay,
        };
        _hotkeyRetryTimer.Tick += (_, _) =>
        {
            _hotkeyRetryTimer.Stop();
            if (_isClosed || _hotkeyService.IsPaused)
            {
                return;
            }

            if (_hotkeyService.Register(this, ShowFromHotkey, _viewModel.Settings.Hotkey))
            {
                _hotkeyRetryTimer = null;
                LogHotkeyDiagnostic("registered-after-retry");
                OnHotkeyRegistrationRecovered();
                return;
            }

            // 首次重试仍失败：告知用户正在后台自动重试，避免静默模式下毫无反馈。
            if (_hotkeyRetryAttempts == 1)
            {
                NotifyHotkeyRegistrationFailed(retryable: true);
            }

            ScheduleHotkeyRetry();
        };
        _hotkeyRetryTimer.Start();
    }

    private void NotifyHotkeyRegistrationFailed(bool retryable)
    {
        if (_hotkeyFailureNotified)
        {
            return;
        }

        _hotkeyFailureNotified = true;
        _viewModel.StatusText = retryable
            ? $"全局快捷键 {CurrentHotkey} 注册失败，正在后台自动重试，冲突解除后会自动恢复"
            : $"全局快捷键 {CurrentHotkey} 注册失败，请更换组合键";
        if (Application.Current is App app)
        {
            app.NotifyHotkeyRegistrationFailed();
        }
    }

    private void OnHotkeyRegistrationRecovered()
    {
        _hotkeyRetryAttempts = 0;
        if (!_hotkeyFailureNotified)
        {
            return;
        }

        _hotkeyFailureNotified = false;
        _viewModel.StatusText = $"全局快捷键 {CurrentHotkey} 已恢复";
        if (Application.Current is App app)
        {
            app.NotifyHotkeyRecovered();
        }
    }

    // 会话解锁/电源恢复时补偿检查：若注册曾失败且当前未被占用或暂停，立即重新尝试。
    private void OnSessionSwitch(object sender, SessionSwitchEventArgs e)
    {
        if (e.Reason is not (SessionSwitchReason.SessionUnlock or SessionSwitchReason.SessionLogon))
        {
            return;
        }

        Dispatcher.BeginInvoke(() => RecheckHotkeyRegistration("session-unlock"));
    }

    private void OnPowerModeChanged(object sender, PowerModeChangedEventArgs e)
    {
        if (e.Mode != PowerModes.Resume)
        {
            return;
        }

        Dispatcher.BeginInvoke(() => RecheckHotkeyRegistration("power-resume"));
    }

    private void RecheckHotkeyRegistration(string reason)
    {
        if (_isClosed || _hotkeyService.IsPaused || _hotkeyService.IsEnabled)
        {
            return;
        }

        LogHotkeyDiagnostic("recheck:" + reason);
        RegisterHotkeyWithRetry();
    }

    private void LogHotkeyDiagnostic(string message)
    {
        App.WriteDiagnosticLog("hotkey:" + message);
    }

    // 配置损坏时只提示一次：给出备份位置，并说明当前使用的是新配置。
    // 静默启动（开机驻留）时不弹窗打断登录流程，改为推迟到用户首次打开主窗口时提示；
    // 因此这里不能只在 Loaded 触发——静默启动的窗口 Loaded 时不可见，会被永久跳过。
    private void ShowConfigLoadWarningOnce()
    {
        if (_configLoadWarningShown || _configLoadWarning is null || !IsVisible)
        {
            return;
        }

        _configLoadWarningShown = true;
        Dispatcher.BeginInvoke(DispatcherPriority.ContextIdle, () =>
        {
            _viewModel.StatusText = "配置文件已损坏，已自动备份并启用新配置";
            MessageBox.Show(
                this,
                _configLoadWarning + "\n\n可在“设置 → 数据与维护”中查看配置位置并恢复备份文件。",
                "FlickD 配置提示",
                MessageBoxButton.OK,
                MessageBoxImage.Warning);
        });
    }

    // 更名后旧快捷方式（仍指向 LanFlow.exe）只提示一次：2.1.0 移除兼容壳后这些固定项会失效。
    // 与配置损坏提示一致，推迟到窗口首次可见时再做，避免打断静默自启。
    private async Task ShowLegacyShortcutNoticeOnceAsync()
    {
        if (_legacyShortcutNoticeShown)
        {
            return;
        }

        // ShellLink.Resolve 可能等待离线目标；不得在 Show 的调用栈上枚举开始菜单。
        _legacyShortcutScan ??= LegacyShortcutAdvisor.ScanAsync(_shortcutService);
        string? notice;
        try
        {
            notice = await _legacyShortcutScan;
        }
        catch (Exception ex)
        {
            _legacyShortcutNoticeShown = true;
            App.WriteDiagnosticLog($"startup:shortcut-scan-failed;type={ex.GetType().Name}");
            return;
        }
        if (notice is null)
        {
            _legacyShortcutNoticeShown = true;
            return;
        }

        await Dispatcher.InvokeAsync(() =>
        {
            if (_legacyShortcutNoticeShown || _isClosed || !IsVisible) return;
            _legacyShortcutNoticeShown = true;
            MessageBox.Show(this, notice, "FlickD", MessageBoxButton.OK, MessageBoxImage.Information);
        }, DispatcherPriority.ApplicationIdle);
    }

    private async void MainWindow_Closed(object? sender, EventArgs e)
    {
        _settingsWindow?.CloseForOwnerShutdown();
        _isClosed = true;
        _feedbackTimer.Stop();
        ((INotifyCollectionChanged)_viewModel.VisibleItems).CollectionChanged -= VisibleItems_CollectionChanged;
        ItemList.SizeChanged -= ItemList_SizeChanged;
        DetachVirtualizingPanel();
        _groupSwitchCoordinator.SwitchRequested -= GroupSwitchCoordinator_SwitchRequested;
        _animationPreferenceService.PreferenceChanged -= AnimationPreferenceService_PreferenceChanged;
        _systemThemeWatcher.AppsLightThemeChanged -= OnSystemAppsThemeChanged;
        _systemThemeWatcher.Dispose();
        _hotkeyRetryTimer?.Stop();
        _hotkeyRetryTimer = null;
        SystemEvents.SessionSwitch -= OnSessionSwitch;
        SystemEvents.PowerModeChanged -= OnPowerModeChanged;
        _contentTransitionCancellation?.Cancel();
        _contentTransitionCancellation?.Dispose();
        _workingSetReclaimDebounce?.Cancel();
        _workingSetReclaimDebounce?.Dispose();
        _animationPreferenceService.Dispose();
        _groupSwitchCoordinator.Dispose();
        _iconCoordinator.Dispose();
        StopHotkeyRetryLoop();
        _hotkeyService.Dispose();
        _screenshotHotkeyService.Dispose();
        _sequenceTriggerHost.Dispose();
        await _iconService.DisposeAsync();
    }

    private void ShowFromHotkey()
    {
        if (!_isClosed && Application.Current is App app) app.ShowMainWindow();
    }

    internal void RaiseFromUserRequest()
    {
        if (_isClosed) return;
        _inactiveRaiseMonitor?.Stop();

        // 模态操作期间不要恢复或聚焦启动器本身；若 Windows 保存了活动的所属对话框，呼出它。
        var hwnd = new WindowInteropHelper(this).Handle;
        if (WindowForeground.TryRaiseOwnedPopup(hwnd)) return;
        if (_isModalOperationActive || !IsEnabled || _cropWindow is not null || !WindowForeground.IsEnabled(hwnd)) return;

        if (WindowState == WindowState.Minimized) WindowState = WindowState.Normal;
        var result = WindowForeground.Raise(hwnd,
            WindowForeground.GetForeground,
            Activate,
            () => WindowForeground.RaiseInZOrder(hwnd, Topmost),
            FocusSearch,
            previous => WindowForeground.TryActivate(hwnd, previous));
        App.WriteDiagnosticLog("launcher:raise;result=" + result);
        if (result is "z-order-raised" or "z-order-restore-failed" or "topmost-raised" or "promotion-failed-top-raised")
            WatchInactiveRaise(hwnd);
    }

    private DispatcherTimer? _inactiveRaiseMonitor;

    private void WatchInactiveRaise(IntPtr hwnd)
    {
        if (!IsVisible || IsActive || KeepPanelOpen) return;
        var external = WindowForeground.GetForeground();
        // Only poll while an explicitly raised, inactive panel is temporarily visible. No hook,
        // keyboard state, input log, focus retry or external window metadata is needed.
        var previousButtons = WindowForeground.GetPointerButtons();
        var deadline = Environment.TickCount64 + 10_000;
        var timer = new DispatcherTimer(DispatcherPriority.Background) { Interval = TimeSpan.FromMilliseconds(30) };
        _inactiveRaiseMonitor = timer;
        timer.Tick += (_, _) =>
        {
            var foreground = WindowForeground.GetForeground();
            if (_isClosed || !IsVisible || IsActive || foreground == hwnd || KeepPanelOpen || IsExiting() ||
                _openContextMenus > 0 || _isContextMenuActivationPending)
            {
                timer.Stop();
                return;
            }

            var buttons = WindowForeground.GetPointerButtons();
            bool outsidePress = (buttons & ~previousButtons) != 0 && WindowForeground.IsPointerOutside(hwnd);
            previousButtons = buttons;
            if (outsidePress || (foreground != IntPtr.Zero && foreground != external) || Environment.TickCount64 >= deadline)
            {
                timer.Stop();
                Hide();
            }
        };
        timer.Start();
    }

    private bool _beingReplaced;

    internal void CloseForReplacement()
    {
        _beingReplaced = true;
        Close();
    }

    // 托盘快捷动作：暂停/恢复全局快捷键。返回切换后的状态文案。
    public string ToggleHotkeyEnabled()
    {
        var next = !_hotkeyService.IsEnabled;
        if (_hotkeyService.SetEnabled(next))
        {
            return next ? "全局快捷键已启用" : "全局快捷键已暂停";
        }

        return "切换全局快捷键失败";
    }

    public bool IsHotkeyEnabled => _hotkeyService.IsEnabled;

    public void SetStatusText(string message) => _viewModel.StatusText = message;

    // 主面板激活后直接输入即搜索：把焦点与光标放到搜索框，无需先点击搜索框。
    public void FocusSearch()
    {
        if (NewGroupOverlay.IsVisible) { NewGroupNameBox.Focus(); return; }
        if (_isEditMode) { EditToggle.Focus(); return; }
        SearchBox.Focus();
        SearchBox.SelectAll();
    }

    public bool ReRegisterHotkey()
    {
        if (!_sequenceTriggerHost.RestartIfBound(out var error))
            LogHotkeyDiagnostic($"sequence-reinstall-failed:error={error}");
        var hotkey = _viewModel.Settings.Hotkey;
        var mainRegistered = _hotkeyService.TryRegister(hotkey);
        var screenshotRegistered = _screenshotHotkeyService.IsRegistered || RegisterScreenshotHotkey();
        if (mainRegistered)
        {
            StopHotkeyRetryLoop();
            if (screenshotRegistered) _viewModel.StatusText = "启动器与截图快捷键已注册";
            return screenshotRegistered;
        }

        _viewModel.StatusText = $"全局快捷键 {TriggerGestureText.Describe(hotkey)} 注册失败，可能被其他程序占用";
        StartHotkeyRetryLoop();
        return false;
    }

    /// <summary>重启前释放主热键，避免新进程启动时旧进程仍占用导致注册失败。</summary>
    public void PrepareForRestart()
    {
        StopHotkeyRetryLoop();
        _hotkeyService.Dispose();
        _screenshotHotkeyService.Dispose();
    }

    private void StartHotkeyRetryLoop()
    {
        StopHotkeyRetryLoop();
        _hotkeyRetryTimer = new DispatcherTimer { Interval = TimeSpan.FromSeconds(15) };
        _hotkeyRetryTimer.Tick += HotkeyRetryTimer_Tick;
        _hotkeyRetryTimer.Start();
    }

    private void StopHotkeyRetryLoop()
    {
        if (_hotkeyRetryTimer is null) return;
        _hotkeyRetryTimer.Stop();
        _hotkeyRetryTimer.Tick -= HotkeyRetryTimer_Tick;
        _hotkeyRetryTimer = null;
    }

    private void HotkeyRetryTimer_Tick(object? sender, EventArgs e)
    {
        var hotkey = _viewModel.Settings.Hotkey;
        if (_hotkeyService.TryRegister(hotkey))
        {
            StopHotkeyRetryLoop();
            _viewModel.StatusText = $"全局快捷键 {hotkey} 注册成功";
        }
    }

    // 截图热键回调：抓屏 → 弹出全屏框选窗口 → 框选后进入标注，Enter/Ctrl+C 复制并关闭。
    private void ShowScreenshotCrop()
    {
        if (_cropWindow is not null) return; // 防重入

        var wasVisible = IsVisible;
        if (wasVisible) Hide();
        var shot = ScreenshotService.CaptureAllScreens();
        if (shot is null)
        {
            if (wasVisible) Show();
            _viewModel.StatusText = "截图失败：无法抓取屏幕";
            return;
        }

        _cropWindow = new ScreenshotCropWindow(shot, _viewModel.Settings);
        _cropWindow.Closed += (_, _) =>
        {
            _cropWindow = null;
            if (wasVisible && !IsVisible && !_isClosed)
            {
                Show();
                WindowState = WindowState.Normal;
            }
        };
        _cropWindow.Show();
    }

    private IntPtr WndProc(IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam, ref bool handled)
    {
        const int wmNcHitTest = 0x0084;
        const int wmNcCalcSize = 0x0083;

        if (msg == wmNcCalcSize)
        {
            // 阻止 WS_THICKFRAME 带来的可调整行为，但保留 DWM 原生阴影
            handled = true;
            return IntPtr.Zero;
        }

        // EnsureHandle 可以在视觉树尚未连接时触发本地消息；PointFromScreen 此时不可用。
        if (msg != wmNcHitTest || !IsVisible || PresentationSource.FromVisual(this) is null || WindowState == WindowState.Maximized)
        {
            return IntPtr.Zero;
        }

        var screenX = lParam.ToInt32() & 0xFFFF;
        var screenY = (lParam.ToInt32() >> 16) & 0xFFFF;
        var point = PointFromScreen(new Point(screenX, screenY));

        const double edge = 6;
        var width = ActualWidth;
        var height = ActualHeight;
        var left = point.X <= edge;
        var right = point.X >= width - edge;
        var top = point.Y <= edge;
        var bottom = point.Y >= height - edge;

        int result;
        if (left && top)
        {
            result = 13; // HTTOPLEFT
        }
        else if (right && top)
        {
            result = 14; // HTTOPRIGHT
        }
        else if (left && bottom)
        {
            result = 16; // HTBOTTOMLEFT
        }
        else if (right && bottom)
        {
            result = 17; // HTBOTTOMRIGHT
        }
        else if (left)
        {
            result = 10; // HTLEFT
        }
        else if (right)
        {
            result = 11; // HTRIGHT
        }
        else if (top)
        {
            result = 12; // HTTOP
        }
        else if (bottom)
        {
            result = 15; // HTBOTTOM
        }
        else
        {
            return IntPtr.Zero;
        }

        handled = true;
        return (IntPtr)result;
    }

    protected override void OnDeactivated(EventArgs e)
    {
        base.OnDeactivated(e);

        if (!IsVisible || KeepPanelOpen || IsExiting())
        {
            return;
        }

        // 延迟到后台优先级再决定是否隐藏：右键弹出 ContextMenu 时窗口会先失焦，
        // 但 ContextMenu 的 Opening 计数可能在失焦事件之后才被派发；
        // 若立即隐藏就会出现“右键闪退”。延迟到 Background 优先级可确保计数已稳定。
        Dispatcher.BeginInvoke(DispatcherPriority.Background, () =>
        {
            if (IsVisible && !IsActive && !KeepPanelOpen && !IsExiting() && _openContextMenus == 0 && !_isContextMenuActivationPending)
            {
                Hide();
            }
        });
    }

    private static bool IsExiting() => ((App)System.Windows.Application.Current).IsExiting;

    protected override void OnClosing(System.ComponentModel.CancelEventArgs e)
    {
        if (_beingReplaced || IsExiting())
        {
            base.OnClosing(e);
            return;
        }

        e.Cancel = true;
        Hide();
        _viewModel.StatusText = "已隐藏到系统托盘";
    }

    private void Header_MouseLeftButtonDown(object sender, MouseButtonEventArgs e)
    {
        if (e.LeftButton == MouseButtonState.Pressed)
        {
            DragMove();
        }
    }

    private void HideWindow_Click(object sender, RoutedEventArgs e) => Hide();

    private void LauncherLayout_PreviewMouseLeftButtonDown(object sender, MouseButtonEventArgs e)
    {
        if (e.OriginalSource is not DependencyObject source ||
            FindAncestor<TextBox>(source) is not null ||
            FindAncestor<Button>(source) is not null ||
            FindAncestor<ListBoxItem>(source) is not null ||
            FindAncestor<ScrollBar>(source) is not null)
        {
            return;
        }

        try
        {
            DragMove();
        }
        catch (InvalidOperationException)
        {
            // 鼠标捕获中断时不影响启动器交互。
        }
    }

    private static T? FindAncestor<T>(DependencyObject? source) where T : DependencyObject
    {
        for (var current = source; current is not null; current = VisualTreeHelper.GetParent(current))
        {
            if (current is T match)
            {
                return match;
            }
        }

        return null;
    }

    private void SearchBox_KeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key == Key.Escape)
        {
            _viewModel.SearchText = string.Empty;
            Focus();
            e.Handled = true;
            return;
        }

        if (e.Key == Key.Enter)
        {
            // 搜索态下 Enter 启动首个命中项（未选中时自动选中第一项）。
            if (string.IsNullOrWhiteSpace(_viewModel.SearchText))
            {
                return;
            }

            if (ItemList.SelectedItem is null && ItemList.Items.Count > 0)
            {
                ItemList.SelectedIndex = 0;
            }

            LaunchSelectedItem();
            e.Handled = true;
            return;
        }

        if (e.Key == Key.Down)
        {
            MoveSearchSelection(1);
            e.Handled = true;
            return;
        }

        if (e.Key == Key.Up)
        {
            MoveSearchSelection(-1);
            e.Handled = true;
        }
    }

    // 输入过程中同步刷新空状态（搜索无结果 vs 分组为空）。
    private void SearchBox_TextChanged(object sender, System.Windows.Controls.TextChangedEventArgs e)
    {
        if (_viewModel is null) return;
        _feedbackTimer.Stop();
        ItemList.SelectedIndex = -1;
        _lastSelectedItemId = null;
        Dispatcher.BeginInvoke(DispatcherPriority.Loaded, () =>
        {
            if (_isClosed) return;
            RefreshEmptyState();
            if (IsSearching) SetCurrentVerticalOffset(0);
        });
    }

    // 搜索框内方向键移动结果选择：不改变搜索文本与分组数据。
    private void MoveSearchSelection(int delta)
    {
        if (ItemList.Items.Count == 0)
        {
            return;
        }

        var index = ItemList.SelectedIndex < 0 ? 0 : Math.Clamp(ItemList.SelectedIndex + delta, 0, ItemList.Items.Count - 1);
        ItemList.SelectedIndex = index;
        ItemList.ScrollIntoView(ItemList.SelectedItem);
    }

    private void ImportManifest_Click(object sender, RoutedEventArgs e)
    {
        var previousStatus = _viewModel.StatusText;
        string? finalStatus = null;
        _isModalOperationActive = true;

        try
        {
            var fileDialog = new Microsoft.Win32.OpenFileDialog
            {
                Title = "选择 FlickD 导入清单",
                Filter = "JSON 清单 (*.json)|*.json|所有文件 (*.*)|*.*",
                DefaultExt = ".json",
                CheckFileExists = true,
                Multiselect = false,
            };

            _viewModel.StatusText = "请选择 import-manifest.json";
            if (fileDialog.ShowDialog(this) != true)
            {
                finalStatus = previousStatus;
                return;
            }

            ImportPreview preview;
            try
            {
                preview = _importManifestService.LoadPreview(fileDialog.FileName, _viewModel.Config);
            }
            catch (ImportManifestException ex)
            {
                MessageBox.Show(this, ex.Message, "导入清单无效", MessageBoxButton.OK, MessageBoxImage.Warning);
                finalStatus = "导入清单校验失败";
                return;
            }

            var previewWindow = new ImportPreviewWindow(preview, selection =>
            {
                var result = _importManifestService.BuildMerge(_viewModel.Config, selection);
                _viewModel.SaveAndApply(result.Config);
                return result;
            })
            {
                Owner = this,
            };

            if (previewWindow.ShowDialog() == true && previewWindow.Result is { } result)
            {
                var successStatus = $"已导入 {result.ImportedItemCount} 个项目，创建 {result.ImportedGroupCount} 个分组，跳过 {result.SkippedItemCount} 个项目";
                finalStatus = successStatus;
                try
                {
                    // 提交已完成；后续仅同步界面，不再把刷新异常误报为保存失败或允许重复提交。
                    _viewModel.RefreshGroups();
                    _viewModel.RefreshVisibleItems();
                    RefreshEmptyState();
                }
                catch (Exception ex)
                {
                    MessageBox.Show(this, $"导入已保存，但界面刷新失败：{ex.Message}\n请重启 FlickD 查看导入结果。", "导入已保存", MessageBoxButton.OK, MessageBoxImage.Warning);
                    finalStatus = $"{successStatus}；界面刷新失败，请重启 FlickD";
                }
            }
            else
            {
                finalStatus = "已取消导入";
            }
        }
        catch (Exception ex)
        {
            MessageBox.Show(this, $"导入失败：{ex.Message}", "导入失败", MessageBoxButton.OK, MessageBoxImage.Error);
            finalStatus = "导入失败，配置未更改";
        }
        finally
        {
            _isModalOperationActive = false;
            _viewModel.StatusText = finalStatus ?? previousStatus;
            Activate();
        }
    }
    // 配置目录由 locator 解析：默认 %APPDATA%\FlickD，或用户自定义位置。
    private static ConfigStore CreateConfigStore(ConfigLocationResolution location)
    {
        // 平台默认 Alt+Space；用户显式保存的热键在 ConfigStore 中不再被改写。
        return new ConfigStore(configDirectory: location.DirectoryPath);
    }

    private static SettingsMaintenanceService CreateMaintenanceService()
    {
        var location = new ConfigLocationService();
        return new SettingsMaintenanceService(
            new ConfigStore(configDirectory: location.Resolve().DirectoryPath),
            new ConfigMigrationService(location),
            location);
    }

    private void OpenSettings_Click(object sender, RoutedEventArgs e)
    {
        if (_settingsWindow is not null && _settingsWindow.IsVisible)
        {
            _settingsWindow.Activate();
            return;
        }

        var session = new SettingsPreviewSession(_viewModel.Settings);
        var original = session.Original;
        session.PreviewRequested += (_, settings) => ApplySettingsPreview(settings);

        var settingsWindow = new SettingsWindow(session, _iconService.Clear, CreateMaintenanceService()) { Owner = this };
        _settingsWindow = settingsWindow;
        settingsWindow.RecordingStateChanged += (_, recording) => _sequenceTriggerHost.SetSuspended(recording);
        _settingsPlacement.Apply(settingsWindow, this);
        settingsWindow.Closed += (_, _) =>
        {
            _sequenceTriggerHost.SetSuspended(false);
            try
            {
                var closeDecision = settingsWindow.CloseDecision;
                var completed = SettingsCloseFlow.TryComplete(
                    session,
                    closeDecision,
                    settingsWindow.FlushPendingPreviews,
                    result =>
                    {
                        if (!_hotkeyService.TryRegister(result.Hotkey))
                        {
                            result.Hotkey = original.Hotkey;
                            _viewModel.StatusText = "快捷键被其他程序占用，已保留原组合键";
                            if (!_hotkeyService.IsRegistered) StartHotkeyRetryLoop();
                        }

                        if (_hotkeyService.IsRegistered) StopHotkeyRetryLoop();

                        if (!_screenshotHotkeyService.TryRegister(result.ScreenshotHotkey))
                        {
                            result.ScreenshotHotkey = original.ScreenshotHotkey;
                            _viewModel.StatusText = "截图快捷键被其他程序占用，已保留原组合键";
                        }

                        var requestedStartup = result.StartWithWindows;
                        result.StartWithWindows = _startupService.SetEnabled(requestedStartup) && _startupService.IsEnabled();
                        if (result.StartWithWindows != requestedStartup)
                        {
                            _viewModel.StatusText = "开机启动设置失败，请检查当前用户注册表权限";
                        }

                        _settingsCoordinator.Apply(result);
                        return _viewModel.Settings.Clone();
                    });

                if (!completed)
                {
                    _settingsCoordinator.Restore(_viewModel.Settings);
                    return;
                }

                _viewModel.StatusText = "设置已保存";
            }
            catch (Exception ex)
            {
                _settingsCoordinator.Restore(_viewModel.Settings);
                _viewModel.StatusText = $"保存失败：{ex.Message}";
            }
            finally
            {
                settingsWindow.DisposePreviewThrottles();
                _settingsWindow = null;
            }
        };

        settingsWindow.Show();
    }

    private Settings ApplyWorkingAppearanceSettings(Settings settings)
    {
        _viewModel.ApplyAppearance(settings, persist: false);
        return _viewModel.Settings.Clone();
    }

    private Settings PersistAppearanceSettings(Settings settings)
    {
        _viewModel.ApplyAppearance(settings, persist: true);
        _groupSwitchCoordinator.UpdateIntentDelay(_viewModel.Settings);
        return _viewModel.Settings.Clone();
    }

    private void ApplySettingsPreview(Settings settings)
    {
        _groupSwitchCoordinator.UpdateIntentDelay(settings);
        _settingsCoordinator.Preview(settings);
    }

    // 跟随系统深浅色：仅当开关开启时，在浅色/深色内置皮肤间自动切换并落盘。
    private void OnSystemAppsThemeChanged(bool isLight)
    {
        var settings = _viewModel.Settings;
        if (!settings.FollowSystemTheme)
        {
            return;
        }

        var skinId = isLight ? ThemePresets.PaperId : ThemePresets.GraphiteId;
        var skin = SkinApplier.Resolve(skinId, settings.CustomThemes);
        if (skin is null
            || string.Equals(settings.ThemeProfileId, SkinApplier.ResolveSkinId(skin), StringComparison.Ordinal))
        {
            return;
        }

        SkinApplier.Apply(settings, skin);
        _settingsCoordinator.Apply(settings);
    }

    private void ApplyLayoutSettings(Settings settings)
    {
        LauncherLayout.Margin = new Thickness(
            settings.ContentPadding,
            Math.Max(8, settings.ContentPadding - 4),
            settings.ContentPadding,
            Math.Max(8, settings.ContentPadding - 4));

        string requestedLayoutMode = NormalizeLayoutMode(settings.LayoutMode);
        bool layoutModeChanged = !string.Equals(_activeLayoutMode, requestedLayoutMode, StringComparison.Ordinal);
        if (layoutModeChanged)
        {
            SaveCurrentViewState(_activeLayoutMode);
        }

        if (layoutModeChanged)
        {
            _iconCoordinator.CancelPending();
        }

        bool cardMode = requestedLayoutMode == SettingsOptionValues.CardLayout;
        ItemList.ItemContainerStyle = (Style)FindResource(
            cardMode ? "LauncherCard" : "LauncherTile");
        ItemList.ItemTemplate = (DataTemplate)FindResource(
            cardMode ? "CardItemTemplate" : "TileItemTemplate");

        var requestedItemsPanel = (ItemsPanelTemplate)FindResource("VirtualizingWrapItemsPanel");
        if (!ReferenceEquals(ItemList.ItemsPanel, requestedItemsPanel))
        {
            DetachVirtualizingPanel();
            ItemList.ItemsPanel = requestedItemsPanel;
        }

        _activeLayoutMode = requestedLayoutMode;
        Dispatcher.BeginInvoke(DispatcherPriority.Loaded, () =>
        {
            AttachVirtualizingPanel();
            RestoreViewState(reuseOffset: !layoutModeChanged);
            if (layoutModeChanged)
            {
                _ = LoadVisibleIconsAsync();
            }
        });
    }

    private void ApplyNavigationSettings(Settings settings)
    {
        bool groupsAtTop = settings.GroupLayout == SettingsOptionValues.GroupTop;
        GroupColumn.Width = groupsAtTop ? new GridLength(0) : new GridLength(settings.GroupNavigationWidth);
        GroupSeparatorColumn.Width = groupsAtTop ? new GridLength(0) : new GridLength(14);
        GroupRow.Height = groupsAtTop ? new GridLength(settings.GroupLabelSize + 8) : new GridLength(0);
        Grid.SetRow(GroupNavigation, groupsAtTop ? 1 : 2);
        Grid.SetColumn(GroupNavigation, 0);
        Grid.SetColumnSpan(GroupNavigation, groupsAtTop ? 3 : 1);
        GroupNavigation.Width = groupsAtTop ? double.NaN : settings.GroupNavigationWidth;
        GroupNavigation.Margin = groupsAtTop ? new Thickness(0, 8, 0, 0) : new Thickness(0, 12, 0, 0);
        GroupSeparator.Visibility = Visibility.Collapsed;
        Grid.SetRow(ItemListHost, 2);
        Grid.SetColumn(ItemListHost, groupsAtTop ? 0 : 2);
        Grid.SetColumnSpan(ItemListHost, groupsAtTop ? 3 : 1);
        ItemListHost.Margin = new Thickness(0, 4, 0, 0);
    }

    private void ApplyAnimationSettings(Settings settings)
    {
        bool animationsDisabled = string.Equals(
                settings.AnimationMode,
                SettingsOptionValues.AnimationOff,
                StringComparison.Ordinal) ||
            (string.Equals(
                 settings.AnimationMode,
                 SettingsOptionValues.AnimationSystem,
                 StringComparison.Ordinal) &&
             !_animationPreferenceService.AreAnimationsEnabled);
        if (animationsDisabled)
        {
            _contentTransitionCancellation?.Cancel();
        }
    }

    private void ApplyIconSizeSettings(Settings unusedSettings) => _ = LoadVisibleIconsAsync();

    private static string NormalizeLayoutMode(string? layoutMode) =>
        layoutMode == SettingsOptionValues.CardLayout
            ? SettingsOptionValues.CardLayout
            : SettingsOptionValues.GridLayout;

    private void VisibleItems_CollectionChanged(object? sender, NotifyCollectionChangedEventArgs e)
    {
        RefreshEmptyState();
        if (IsSearching)
        {
            _ = LoadVisibleIconsAsync();
            return;
        }
        PreserveCurrentSnapshotAfterCollectionChange();
        _ = LoadVisibleIconsAsync();
        Dispatcher.BeginInvoke(DispatcherPriority.Loaded, () => RestoreViewState(reuseOffset: true));
    }

    private void ItemList_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (ItemList.SelectedItem is LauncherItem item)
        {
            _lastSelectedItemId = item.Id;
        }

        SaveCurrentViewState(_activeLayoutMode);
    }

    private void ItemList_PreviewKeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key == Key.Enter)
        {
            LaunchSelectedItem();
            e.Handled = true;
            return;
        }

        if (e.Key == Key.Space)
        {
            if (ItemList.SelectedIndex < 0 && ItemList.Items.Count > 0)
            {
                ItemList.SelectedIndex = 0;
            }

            FocusSelectedContainer();
            e.Handled = true;
            return;
        }

        if (_activeLayoutMode == "list" ||
            e.Key is not (Key.Left or Key.Right or Key.Up or Key.Down) ||
            ItemList.Items.Count == 0)
        {
            return;
        }

        AttachVirtualizingPanel();
        int columns = Math.Max(1, _wrapPanel?.RealizedRange.Columns ?? 1);
        int currentIndex = ItemList.SelectedIndex >= 0 ? ItemList.SelectedIndex : 0;
        var direction = e.Key switch
        {
            Key.Left => NavigationDirection.Left,
            Key.Right => NavigationDirection.Right,
            Key.Up => NavigationDirection.Up,
            _ => NavigationDirection.Down
        };
        var layout = new VirtualizingWrapLayout(
            _viewModel.Settings.CardWidth,
            _viewModel.Settings.CardHeight,
            _viewModel.Settings.ItemSpacing,
            _viewModel.Settings.RowSpacing,
            bufferRows: 1);
        int nextIndex = layout.MoveIndex(currentIndex, direction, ItemList.Items.Count, columns);
        ItemList.SelectedIndex = nextIndex;
        ItemList.ScrollIntoView(ItemList.Items[nextIndex]);
        Dispatcher.BeginInvoke(DispatcherPriority.Loaded, FocusSelectedContainer);
        e.Handled = true;
    }

    private void SaveCurrentViewState(string layoutMode)
    {
        if (IsSearching || _viewModel.SelectedGroup is not { } group)
        {
            return;
        }

        string? selectedId = (ItemList.SelectedItem as LauncherItem)?.Id ?? _lastSelectedItemId;
        string? focusedId = (FindAncestor<ListBoxItem>(Keyboard.FocusedElement as DependencyObject)?.DataContext as LauncherItem)?.Id;
        _viewStateSnapshots[(group.Id, layoutMode)] = new ViewStateSnapshot(
            selectedId,
            focusedId,
            GetCurrentVerticalOffset());
    }

    private void PreserveCurrentSnapshotAfterCollectionChange()
    {
        if (_viewModel.SelectedGroup is not { } group)
        {
            return;
        }

        var key = (group.Id, _activeLayoutMode);
        _viewStateSnapshots.TryGetValue(key, out ViewStateSnapshot? previous);
        string? selectedId = (ItemList.SelectedItem as LauncherItem)?.Id
            ?? previous?.SelectedItemId
            ?? _lastSelectedItemId;
        string? focusedId = (FindAncestor<ListBoxItem>(Keyboard.FocusedElement as DependencyObject)?.DataContext as LauncherItem)?.Id
            ?? previous?.FocusedItemId;
        _viewStateSnapshots[key] = new ViewStateSnapshot(
            selectedId,
            focusedId,
            GetCurrentVerticalOffset());
    }

    private void RestoreViewState(bool reuseOffset)
    {
        if (IsSearching || _viewModel.SelectedGroup is not { } group)
        {
            return;
        }

        _viewStateSnapshots.TryGetValue((group.Id, _activeLayoutMode), out ViewStateSnapshot? snapshot);
        string? selectedId = snapshot?.SelectedItemId ?? _lastSelectedItemId;
        LauncherItem? selected = selectedId is null
            ? null
            : _viewModel.VisibleItems.FirstOrDefault(item => string.Equals(item.Id, selectedId, StringComparison.Ordinal));

        if (selected is not null)
        {
            ItemList.SelectedItem = selected;
        }

        if (reuseOffset && snapshot is not null)
        {
            SetCurrentVerticalOffset(snapshot.VerticalOffset);
        }
        else if (selected is not null)
        {
            ItemList.ScrollIntoView(selected);
        }

        string? focusId = snapshot?.FocusedItemId;
        if (focusId is null)
        {
            return;
        }

        // 只有「焦点本来就在列表里」时才把焦点还给磁贴。
        // 之前无条件 Focus() 会抢走搜索框的焦点，导致面板一弹出就有一个磁贴亮着强调色边框——
        // 看起来像「上一个打开的应用」被选中且关不掉。启动器弹出时焦点应该永远在搜索框。
        if (!ItemList.IsKeyboardFocusWithin)
        {
            return;
        }

        LauncherItem? focused = _viewModel.VisibleItems.FirstOrDefault(
            item => string.Equals(item.Id, focusId, StringComparison.Ordinal));
        if (focused is not null && ItemList.ItemContainerGenerator.ContainerFromItem(focused) is ListBoxItem container)
        {
            container.Focus();
        }
    }

    private double GetCurrentVerticalOffset()
    {
        AttachVirtualizingPanel();
        if (_wrapPanel is not null)
        {
            return _wrapPanel.VerticalOffset;
        }

        return FindVisualChild<ScrollViewer>(ItemList)?.VerticalOffset ?? 0;
    }

    private void SetCurrentVerticalOffset(double offset)
    {
        AttachVirtualizingPanel();
        if (_wrapPanel is not null)
        {
            _wrapPanel.SetVerticalOffset(offset);
            return;
        }

        FindVisualChild<ScrollViewer>(ItemList)?.ScrollToVerticalOffset(offset);
    }

    private void FocusSelectedContainer()
    {
        if (ItemList.SelectedItem is not null &&
            ItemList.ItemContainerGenerator.ContainerFromItem(ItemList.SelectedItem) is ListBoxItem container)
        {
            container.Focus();
        }
    }

    private void AttachVirtualizingPanel()
    {
        var panel = FindVisualChild<VirtualizingWrapPanel>(ItemList);
        if (!ReferenceEquals(panel, _wrapPanel))
        {
            if (_wrapPanel is not null)
            {
                _wrapPanel.ViewportChanged -= VirtualizingPanel_ViewportChanged;
            }

            _wrapPanel = panel;
            if (_wrapPanel is not null)
            {
                _wrapPanel.ViewportChanged += VirtualizingPanel_ViewportChanged;
            }
        }

        var scrollViewer = FindVisualChild<ScrollViewer>(ItemList);
        if (!ReferenceEquals(scrollViewer, _itemScrollViewer))
        {
            if (_itemScrollViewer is not null)
            {
                _itemScrollViewer.ScrollChanged -= ItemScrollViewer_ScrollChanged;
            }

            _itemScrollViewer = scrollViewer;
            if (_itemScrollViewer is not null)
            {
                _itemScrollViewer.ScrollChanged += ItemScrollViewer_ScrollChanged;
            }
        }
    }

    private void DetachVirtualizingPanel()
    {
        if (_wrapPanel is not null)
        {
            _wrapPanel.ViewportChanged -= VirtualizingPanel_ViewportChanged;
            _wrapPanel = null;
        }

        if (_itemScrollViewer is not null)
        {
            _itemScrollViewer.ScrollChanged -= ItemScrollViewer_ScrollChanged;
            _itemScrollViewer = null;
        }
    }

    private void VirtualizingPanel_ViewportChanged(object? sender, ViewportRange range)
    {
        _ = LoadVisibleIconsAsync(range);
        if (_viewModel.SelectedGroup is { } group)
        {
            _uiPerformanceTrace.ContentStable(group.Id, _wrapPanel?.RealizedIndices.Count ?? 0);
        }
    }

    private void ItemScrollViewer_ScrollChanged(object sender, ScrollChangedEventArgs e)
    {
        if (_wrapPanel is null && e.VerticalChange != 0)
        {
            _ = LoadVisibleIconsAsync();
        }
    }

    private void ItemList_SizeChanged(object sender, SizeChangedEventArgs e)
    {
        Dispatcher.BeginInvoke(DispatcherPriority.Loaded, () =>
        {
            AttachVirtualizingPanel();
            _ = LoadVisibleIconsAsync();
        });
    }

    private void ScheduleInitialItemRealization()
    {
        if (!_isClosed && IsVisible && ItemList.IsLoaded)
            CheckItemRealization(++_realizationGeneration);
    }

    private async void CheckItemRealization(int generation)
    {
        // 先让 WPF 完成布局，再验证真实容器。隐藏或重复呼出时旧检查自动失效。
        await Dispatcher.Yield(DispatcherPriority.Background);
        for (int attempt = 1; attempt <= 5; attempt++)
        {
            if (_isClosed || generation != _realizationGeneration || !IsVisible || !ItemList.IsLoaded)
                return;
            if (_viewModel.VisibleItems.Count == 0) return;
            AttachVirtualizingPanel();
            if (HasVisibleContainer(ItemList))
            {
                if (attempt > 1) App.WriteDiagnosticLog($"startup:content-recovered;attempt={attempt}");
                return;
            }

            App.WriteDiagnosticLog($"startup:content-recovery;attempt={attempt};items={ItemList.Items.Count};width={ItemList.ActualWidth};height={ItemList.ActualHeight}");
            if (attempt == 5) return;
            ItemList.GetBindingExpression(ItemsControl.ItemsSourceProperty)?.UpdateTarget();
            if (attempt == 3 && ItemList.ActualWidth > 0 && ItemList.ActualHeight > 0)
                ItemList.Items.Refresh();
            ItemList.InvalidateMeasure();
            ItemList.InvalidateArrange();
            _wrapPanel?.InvalidateMeasure();
            _wrapPanel?.InvalidateArrange();
            await Task.Delay(50 << (attempt - 1));
        }
    }

    internal static bool HasVisibleContainer(ListBox list)
    {
        if (list.ActualWidth <= 0 || list.ActualHeight <= 0) return false;
        var viewport = new Rect(list.RenderSize);
        var panel = FindVisualChild<VirtualizingPanel>(list);
        if (panel is null) return false;
        for (int i = 0; i < VisualTreeHelper.GetChildrenCount(panel); i++)
        {
            if (VisualTreeHelper.GetChild(panel, i) is ListBoxItem { IsVisible: true, ActualWidth: > 0, ActualHeight: > 0 } item &&
                list.ItemContainerGenerator.IndexFromContainer(item) >= 0 &&
                item.TransformToAncestor(list).TransformBounds(new Rect(item.RenderSize)).IntersectsWith(viewport))
                return true;
        }
        return false;
    }

    private static T? FindVisualChild<T>(DependencyObject parent) where T : DependencyObject
    {
        for (int index = 0; index < VisualTreeHelper.GetChildrenCount(parent); index++)
        {
            DependencyObject child = VisualTreeHelper.GetChild(parent, index);
            if (child is T match)
            {
                return match;
            }

            if (FindVisualChild<T>(child) is { } descendant)
            {
                return descendant;
            }
        }

        return null;
    }

    private void ToggleEditMode_Click(object sender, RoutedEventArgs e) => SetEditMode(!_isEditMode, null);

    private void SetEditMode(bool enabled, string? statusText)
    {
        _isEditMode = enabled;
        IsEditMode = enabled;
        SearchBox.IsEnabled = !enabled;
        SearchPrompt.Text = enabled ? "正在整理 · 拖动调整顺序，Esc 完成" : "搜索所有分组 · 支持拼音首字母";
        EditToggle.Content = enabled ? "完成" : "整理";
        if (enabled) EditToggle.SetResourceReference(BackgroundProperty, "AccentSoftBrush");
        else EditToggle.ClearValue(BackgroundProperty);
        _feedbackTimer.Stop();
        if (statusText is not null) _viewModel.StatusText = statusText;
        RefreshEmptyState();
        FocusSearch();
    }

    private void GroupNavigation_GroupInvoked(object sender, GroupNavigationEventArgs e)
    {
        if (IsSearching) ClearQuery_Click(sender, e);
        SyncSelectedGroupWithCoordinator();
        _groupSwitchCoordinator.RequestClick(e.Group);
    }

    private void GroupNavigation_GroupHovered(object sender, GroupNavigationEventArgs e)
    {
        if (_isEditMode || IsSearching || KeepPanelOpen || _openContextMenus > 0 ||
            _viewModel.Settings.GroupSwitchMode != SettingsOptionValues.GroupSwitchHover)
        {
            return;
        }

        SyncSelectedGroupWithCoordinator();
        if (e.IsActive)
        {
            _groupSwitchCoordinator.BeginHover(e.Group);
        }
        else
        {
            _groupSwitchCoordinator.CancelHover(e.Group);
        }
    }

    private void GroupNavigation_GroupDragHovered(object sender, GroupNavigationEventArgs e)
    {
        if (!_isEditMode || _draggedItem is null || _dragDropCoordinator.StartedWhileFiltering)
        {
            return;
        }

        SyncSelectedGroupWithCoordinator();
        if (e.IsActive)
        {
            ShowDropHint($"松开移到「{e.Group.Name}」");
            _groupSwitchCoordinator.BeginDragHover(e.Group);
        }
        else
        {
            ClearDropHint();
            _groupSwitchCoordinator.CancelDragHover(e.Group);
        }
    }

    private void GroupNavigation_GroupDropped(object sender, GroupNavigationEventArgs e)
    {
        _groupSwitchCoordinator.EndDrag();
        if (!_isEditMode || _draggedItem is null || !_dragDropCoordinator.IsActive)
        {
            return;
        }

        _dragDropCoordinator.Drop(
            _dragDropCoordinator.Generation,
            e.Group,
            e.Group.Items,
            e.Group.Items.Count);
        _draggedItem = null;
        RefreshEmptyState();
    }

    // 编辑模式下分组标签拖拽排序：把 source 移到 target 前/后并保存。
    private void GroupNavigation_GroupReorderRequested(object sender, GroupNavigationEventArgs e)
    {
        if (!_isEditMode || e.Group is not { } source || e.TargetGroup is not { } target)
        {
            return;
        }

        var groups = _viewModel.Config.Groups;
        var sourceIndex = groups.IndexOf(source);
        var targetIndex = groups.IndexOf(target);

        // 顺序规则在 Core（P2/W1）：UI 只传索引并应用返回的新顺序，不做索引运算。
        var result = WorkspaceOrganizer.MoveGroup(groups, sourceIndex, targetIndex);
        if (!result.IsMoved)
        {
            return;
        }

        for (var i = 0; i < result.Groups.Count; i++)
        {
            var currentIndex = groups.IndexOf(result.Groups[i]);
            if (currentIndex != i)
            {
                groups.Move(currentIndex, i);
            }
        }

        _groupSwitchCoordinator.SelectedGroupId = _viewModel.SelectedGroup?.Id;
        _viewModel.RefreshGroups();
        _viewModel.Save();
        _viewModel.StatusText = "分组顺序已更新";
    }
    private void GroupSwitchCoordinator_SwitchRequested(
        object? sender,
        GroupSwitchRequestedEventArgs e)
    {
        if (e.Generation <= _latestGroupSwitchGeneration)
        {
            return;
        }

        _latestGroupSwitchGeneration = e.Generation;
        SelectGroup(e.Group, e.Generation);
    }

    private void SyncSelectedGroupWithCoordinator() =>
        _groupSwitchCoordinator.SelectedGroupId = _viewModel.SelectedGroup?.Id;

    private void GroupNavigation_PreviewMouseRightButtonDown(object sender, MouseButtonEventArgs e)
    {
        _isContextMenuActivationPending = true;
        Dispatcher.BeginInvoke(
            DispatcherPriority.ApplicationIdle,
            () => _isContextMenuActivationPending = false);

        if (FindAncestor<ListBoxItem>(e.OriginalSource as DependencyObject) is not { DataContext: Group group } container)
        {
            return;
        }

        var contextMenu = BuildGroupContextMenu(group);
        contextMenu.Opened += GroupContextMenu_Opened;
        container.ContextMenu = contextMenu;
    }

    private void GroupContextMenu_Opened(object sender, RoutedEventArgs e)
    {
        _isContextMenuActivationPending = false;
        _openContextMenus++;
    }

    private void SelectGroup(Group group, long generation)
    {
        if (string.Equals(_viewModel.SelectedGroup?.Id, group.Id, StringComparison.Ordinal))
        {
            SyncSelectedGroupWithCoordinator();
            return;
        }

        bool cacheHit = _viewStateSnapshots.ContainsKey((group.Id, _activeLayoutMode));
        _contentTransitionCancellation?.Cancel();
        SaveCurrentViewState(_activeLayoutMode);
        _uiPerformanceTrace.GroupSwitchStarted(group.Id);

        _viewModel.SelectedGroup = group;
        _viewModel.SearchText = string.Empty;
        _groupSwitchCoordinator.SelectedGroupId = group.Id;
        _uiPerformanceTrace.SelectionAcknowledged(group.Id);
        PersistLastGroupSelection();
        RefreshEmptyState();

        Dispatcher.BeginInvoke(
            DispatcherPriority.Loaded,
            () => _ = CompleteGroupSwitchAsync(group, generation, cacheHit));
    }

    // 记住上次停留的分组：保存失败不影响本次切换，仅在状态栏给出提示。
    private void PersistLastGroupSelection()
    {
        try
        {
            _viewModel.Save();
        }
        catch (Exception ex)
        {
            _viewModel.StatusText = "分组切换已生效，但保存失败：" + ex.Message;
        }
    }
    private async Task CompleteGroupSwitchAsync(Group group, long generation, bool cacheHit)
    {
        if (generation != _latestGroupSwitchGeneration ||
            !string.Equals(_viewModel.SelectedGroup?.Id, group.Id, StringComparison.Ordinal))
        {
            return;
        }

        AttachVirtualizingPanel();
        RestoreViewState(reuseOffset: true);
        _uiPerformanceTrace.ContentStable(
            group.Id,
            _wrapPanel?.RealizedIndices.Count ?? ItemList.Items.Count);

        _contentTransitionCancellation?.Dispose();
        var cancellation = new CancellationTokenSource();
        _contentTransitionCancellation = cancellation;
        bool animate = ContentTransitionController.ShouldAnimate(
            _viewModel.Settings.AnimationMode,
            _animationPreferenceService.AreAnimationsEnabled,
            cacheHit,
            _viewModel.Settings.GroupTransitionAnimation);

        try
        {
            await _contentTransitionController.PlayAsync(ItemListHost, animate, cancellation.Token);
        }
        finally
        {
            if (ReferenceEquals(_contentTransitionCancellation, cancellation))
            {
                _contentTransitionCancellation = null;
            }

            cancellation.Dispose();
        }

        ScheduleWorkingSetReclaim();
    }

    private void ScheduleWorkingSetReclaim()
    {
        if (_isClosed)
        {
            return;
        }

        _workingSetReclaimDebounce?.Cancel();
        _workingSetReclaimDebounce?.Dispose();
        var debounce = new CancellationTokenSource();
        _workingSetReclaimDebounce = debounce;
        _ = ReclaimWorkingSetAfterIdleAsync(debounce.Token);
    }

    private static async Task ReclaimWorkingSetAfterIdleAsync(CancellationToken cancellationToken)
    {
        try
        {
            await Task.Delay(800, cancellationToken);
        }
        catch (OperationCanceledException)
        {
            return;
        }

        await Task.Run(() =>
        {
            GC.Collect();
            GC.WaitForPendingFinalizers();
            GC.Collect();
            using var process = System.Diagnostics.Process.GetCurrentProcess();
            SetProcessWorkingSetSize(process.Handle, new IntPtr(-1), new IntPtr(-1));
        }, CancellationToken.None);
    }

    [System.Runtime.InteropServices.DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool SetProcessWorkingSetSize(
        IntPtr process,
        IntPtr minimumWorkingSetSize,
        IntPtr maximumWorkingSetSize);

    private void AnimationPreferenceService_PreferenceChanged(object? sender, EventArgs e)
    {
        if (string.Equals(
                _viewModel.Settings.AnimationMode,
                SettingsOptionValues.AnimationSystem,
                StringComparison.Ordinal) &&
            !_animationPreferenceService.AreAnimationsEnabled)
        {
            _contentTransitionCancellation?.Cancel();
        }
    }

    private void RefreshEmptyState()
    {
        UpdatePanelChrome();
        var hasItems = _viewModel.VisibleItems.Any();
        EmptyPanel.Visibility = hasItems ? Visibility.Collapsed : Visibility.Visible;
        if (hasItems)
        {
            return;
        }

        var isSearching = !string.IsNullOrWhiteSpace(_viewModel.SearchText);
        EmptyGroupHint.Visibility = isSearching ? Visibility.Collapsed : Visibility.Visible;
        EmptyActions.Visibility = EmptyGroupHint.Visibility;
        EmptySearchHint.Visibility = isSearching ? Visibility.Visible : Visibility.Collapsed;
        EmptyTitle.Text = isSearching ? "没有匹配的项目" : "这个分组还是空的";
        // E721 = 搜索，E838 = 文件夹（E8B7 是「页」，实测不是文件夹）。空分组给「往里放东西」的暗示，搜索无结果给「再找找」的暗示。
        EmptyIcon.Text = isSearching ? "\uE721" : "\uE838";
    }

    private async Task LoadVisibleIconsAsync(ViewportRange? requestedRange = null)
    {
        if (_isClosed || !IsVisible || _viewModel.VisibleItems.Count == 0)
        {
            return;
        }

        AttachVirtualizingPanel();
        var viewport = requestedRange ?? GetCurrentIconViewport();
        var pixelSize = Math.Max(
            16,
            (int)Math.Ceiling(_viewModel.Settings.IconSize * VisualTreeHelper.GetDpi(this).DpiScaleX));
        var themeVariant = _viewModel.Settings.Theme;

        await _iconCoordinator.RefreshAsync(
            _viewModel.VisibleItems,
            viewport,
            pixelSize,
            themeVariant,
            default);
        await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);

        if (_isClosed || !IsVisible || _viewModel.SelectedGroup is not { } selectedGroup)
        {
            return;
        }

        await _iconCoordinator.PreheatAsync(
            _viewModel.Config.Groups,
            selectedGroup.Id,
            pixelSize,
            themeVariant,
            default);
    }

    private ViewportRange GetCurrentIconViewport()
    {
        if (_viewModel.VisibleItems.Count == 0)
        {
            return ViewportRange.Empty;
        }

        if (_wrapPanel is { RealizedRange.FirstIndex: >= 0 } panel)
        {
            return panel.RealizedRange;
        }

        if (_activeLayoutMode == "list")
        {
            var realizedIndices = new List<int>();
            CollectRealizedItemIndices(ItemList, realizedIndices);
            if (realizedIndices.Count > 0)
            {
                return new ViewportRange(realizedIndices.Min(), realizedIndices.Max(), 1);
            }
        }

        return GetInitialIconViewport();
    }

    private ViewportRange GetInitialIconViewport()
    {
        var itemCount = _viewModel.VisibleItems.Count;
        var availableWidth = Math.Max(1, ItemList.ActualWidth - ItemList.Padding.Left - ItemList.Padding.Right);
        var availableHeight = Math.Max(1, ItemList.ActualHeight - ItemList.Padding.Top - ItemList.Padding.Bottom);
        int firstScreenCount;

        if (_activeLayoutMode == "list")
        {
            firstScreenCount = Math.Max(1, (int)Math.Ceiling(availableHeight / Math.Max(1, _viewModel.Settings.CardHeight)));
        }
        else
        {
            var itemWidth = Math.Max(1, _viewModel.Settings.CardWidth + _viewModel.Settings.ItemSpacing);
            var itemHeight = Math.Max(1, _viewModel.Settings.CardHeight + _viewModel.Settings.RowSpacing);
            var columns = Math.Max(1, (int)(availableWidth / itemWidth));
            var rows = Math.Max(1, (int)Math.Ceiling(availableHeight / itemHeight));
            firstScreenCount = columns * rows;
        }

        return new ViewportRange(0, Math.Min(itemCount, firstScreenCount) - 1, Math.Max(1, firstScreenCount));
    }

    private void CollectRealizedItemIndices(DependencyObject parent, ICollection<int> indices)
    {
        for (var childIndex = 0; childIndex < VisualTreeHelper.GetChildrenCount(parent); childIndex++)
        {
            var child = VisualTreeHelper.GetChild(parent, childIndex);
            if (child is ListBoxItem container)
            {
                var itemIndex = ItemList.ItemContainerGenerator.IndexFromContainer(container);
                if (itemIndex >= 0)
                {
                    indices.Add(itemIndex);
                }

                continue;
            }

            CollectRealizedItemIndices(child, indices);
        }
    }

    private void ItemList_MouseDoubleClick(object sender, MouseButtonEventArgs e)
    {
        if (!_isEditMode && !_viewModel.Settings.OpenItemsOnSingleClick &&
            GetParent<ListBoxItem>(e.OriginalSource as DependencyObject)?.DataContext is LauncherItem item)
        {
            ItemList.SelectedItem = item;
            LaunchSelectedItem();
        }
    }

    private void ItemList_PreviewMouseLeftButtonDown(object sender, MouseButtonEventArgs e)
    {
        if (!_isEditMode)
        {
            return;
        }

        var item = GetParent<ListBoxItem>(e.OriginalSource as DependencyObject);
        if (GetParent<Button>(e.OriginalSource as DependencyObject)?.Tag as string == "DeleteItem")
        {
            return;
        }

        if (item?.DataContext is LauncherItem launcherItem && _viewModel.SelectedGroup is { } group)
        {
            ItemList.SelectedItem = launcherItem;
            _dragStartPoint = e.GetPosition(ItemList);
            _draggedItem = launcherItem;
            _dragDropCoordinator.Begin(
                launcherItem,
                group,
                !string.IsNullOrWhiteSpace(_viewModel.SearchText));
        }
    }

    private static T? GetParent<T>(DependencyObject? element) where T : DependencyObject
    {
        while (element is not null)
        {
            if (element is T parent)
            {
                return parent;
            }

            element = System.Windows.Media.VisualTreeHelper.GetParent(element);
        }

        return null;
    }

    private void Item_PreviewMouseRightButtonDown(object sender, MouseButtonEventArgs e)
    {
        _isContextMenuActivationPending = true;
        Dispatcher.BeginInvoke(DispatcherPriority.ApplicationIdle, () => _isContextMenuActivationPending = false);
        if (sender is FrameworkElement { DataContext: LauncherItem item } fe)
        {
            ItemList.SelectedItem = item;
            fe.ContextMenu = BuildItemContextMenu(item);
        }
    }

    private void ItemContextMenu_Opening(object sender, ContextMenuEventArgs e)
    {
        _isContextMenuActivationPending = false;
        _openContextMenus++;
        if (sender is FrameworkElement { DataContext: LauncherItem item })
        {
            ItemList.SelectedItem = item;
        }
    }

    private ContextMenu BuildItemContextMenu(LauncherItem item)
    {
        var menu = new ContextMenu { Style = (Style)FindResource("LauncherContextMenu") };
        menu.Closed += LauncherContextMenu_Closed;
        var itemStyle = (Style)FindResource("LauncherMenuItem");

        var edit = new MenuItem { Header = "编辑名称、路径与别名…", Style = itemStyle };
        edit.Click += EditSelectedItem_Click;
        var remove = new MenuItem { Header = "移除启动项", ToolTip = "不会删除原文件", Style = itemStyle };
        remove.Click += RemoveSelectedItem_Click;

        var moveMenu = new MenuItem { Header = "移动到分组", Style = itemStyle };
        var currentGroup = FindOwner(item);
        if (currentGroup != null && _viewModel.Config?.Groups != null)
        {
            foreach (var group in _viewModel.Config.Groups)
            {
                if (group == currentGroup) continue;
                var sub = new MenuItem { Header = group.Name, Tag = group, Style = itemStyle };
                sub.Click += MoveItemToGroupMenu_Click;
                moveMenu.Items.Add(sub);
            }
        }
        if (moveMenu.Items.Count == 0) moveMenu.IsEnabled = false;

        var locate = new MenuItem { Header = "打开所在文件夹", Style = itemStyle };
        locate.Click += (_, _) => OpenContainingFolder(item);
        menu.Items.Add(locate);
        menu.Items.Add(edit);
        menu.Items.Add(moveMenu);
        menu.Items.Add(remove);
        return menu;
    }

    private void MoveItemToGroupMenu_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not MenuItem { Tag: Group targetGroup } || ItemList.SelectedItem is not LauncherItem item) return;
        var sourceGroup = FindOwner(item);
        if (sourceGroup is null || sourceGroup == targetGroup) return;
        MoveItemWithCoordinator(item, sourceGroup, targetGroup, targetGroup.Items.Count);
    }

    private void DeleteButton_MouseEnter(object sender, MouseEventArgs e)
    {
        if (sender is Button button) button.Foreground = new SolidColorBrush(Color.FromRgb(0xFF, 0x4D, 0x4D));
    }

    private void DeleteButton_MouseLeave(object sender, MouseEventArgs e)
    {
        if (sender is Button button) button.Foreground = new SolidColorBrush(Colors.White);
    }

    private void ResizeGrip_DragDelta(object sender, DragDeltaEventArgs e)
    {
        Width = Math.Max(MinWidth, Width + e.HorizontalChange);
        Height = Math.Max(MinHeight, Height + e.VerticalChange);
    }

    private void LaunchSelectedItem_Click(object sender, RoutedEventArgs e) => LaunchSelectedItem();

    // 启动目标程序走 Windows Shell（UseShellExecute=true）。部分目标（Store 应用、需 COM
    // 激活、文件关联触发慢处理器的程序）会让 ShellExecuteEx 在调用线程上阻塞 2-3 秒。若直接跑在
    // UI 线程会导致面板卡死，因此先立即隐藏面板，再把实际启动放到后台线程，UI 全程不阻塞。
    private void LaunchSelectedItem()
    {
        if (_isEditMode || ItemList.SelectedItem is not LauncherItem item)
        {
            return;
        }

        // 启动后立刻清掉选中与焦点：面板下次弹出时不该有任何一个磁贴还亮着。
        // 选中态是给键盘导航用的临时光标，不是「最近打开」标记。
        ClearItemSelection();

        LaunchEntry(item);
    }

    private async void LaunchEntry(LauncherItem item)
    {
        // 先隐藏面板，避免 ShellExecute 阻塞期间界面卡顿。
        if (!_isEditMode)
        {
            Hide();
        }

        try
        {
            await Task.Run(() => _launcherService.Open(item.Path));
            item.UseCount++;
            item.LastUsedUtc = DateTimeOffset.UtcNow;
            _viewModel.RefreshVisibleItems();
            _viewModel.Save();
            _viewModel.StatusText = $"已启动：{item.Name}";
        }
        catch (Exception exception)
        {
            _viewModel.StatusText = "无法启动项目";
            MessageBox.Show(exception.Message, "启动失败", MessageBoxButton.OK, MessageBoxImage.Error);
        }
    }

    // 清掉列表选中态与磁贴上的键盘焦点。
    // 两者都会让磁贴亮起强调色描边，面板重新弹出时残留这一层会被误读成「这个应用正在运行」。
    private void ClearItemSelection()
    {
        _lastSelectedItemId = null;
        ItemList.SelectedItem = null;

        // 焦点还留在某个磁贴里就把它收到列表本身：列表有焦点但没有 item 有焦点时不会画任何描边，
        // 方向键导航依然可用（从第 0 项重新开始）。
        if (Keyboard.FocusedElement is DependencyObject focused && FindAncestor<ListBoxItem>(focused) is not null)
        {
            ItemList.Focus();
        }
    }

    private void AddGroup_Click(object sender, RoutedEventArgs e)
    {
        NewGroupNameBox.Text = GetUniqueGroupName("新建分组");
        NewGroupOverlay.Visibility = Visibility.Visible;
        NewGroupNameBox.Focus();
        NewGroupNameBox.SelectAll();
    }

    private void NewGroupNameBox_KeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key == Key.Enter)
        {
            ConfirmNewGroup();
            e.Handled = true;
        }
        else if (e.Key == Key.Escape)
        {
            CloseNewGroupOverlay();
            e.Handled = true;
        }
    }

    private void ConfirmNewGroup_Click(object sender, RoutedEventArgs e) => ConfirmNewGroup();

    private void CancelNewGroup_Click(object sender, RoutedEventArgs e) => CloseNewGroupOverlay();

    private void ConfirmNewGroup()
    {
        var name = NewGroupNameBox.Text.Trim();
        if (string.IsNullOrWhiteSpace(name))
        {
            _viewModel.StatusText = "请输入分组名称";
            NewGroupNameBox.Focus();
            return;
        }

        if (_viewModel.Config.Groups.Any(group => string.Equals(group.Name, name, StringComparison.OrdinalIgnoreCase)))
        {
            _viewModel.StatusText = "已存在同名分组";
            NewGroupNameBox.Focus();
            NewGroupNameBox.SelectAll();
            return;
        }

        var group = new Group { Name = name };
        _viewModel.Config.Groups.Add(group);
        _viewModel.SelectedGroup = group;
        _viewModel.Save();
        RefreshEmptyState();
        CloseNewGroupOverlay();
    }

    private void CloseNewGroupOverlay()
    {
        NewGroupOverlay.Visibility = Visibility.Collapsed;
        FocusSearch();
    }

    private void RenameSelectedGroup_Click(object sender, RoutedEventArgs e)
    {
        if (_viewModel.SelectedGroup is { } group)
        {
            RenameGroup(group);
        }
    }

    private void RenameGroup(Group group)
    {
        var dialog = new Views.EditGroupWindow(group.Name, "重命名分组") { Owner = this };
        if (!ShowPanelDialog(dialog))
        {
            return;
        }

        group.Name = dialog.GroupName;
        _viewModel.RefreshGroups();
        _viewModel.Save();
    }

    private void DeleteSelectedGroup_Click(object sender, RoutedEventArgs e)
    {
        if (_viewModel.SelectedGroup is { } group)
        {
            DeleteGroup(group);
        }
    }

    private void DeleteGroup(Group group)
    {
        if (MessageBox.Show(this, $"删除分组“{group.Name}”及其中的启动项？不会删除原文件。", "删除分组", MessageBoxButton.YesNo, MessageBoxImage.Warning, MessageBoxResult.No) != MessageBoxResult.Yes)
        {
            return;
        }

        var index = _viewModel.Config.Groups.IndexOf(group);
        _viewModel.Config.Groups.Remove(group);
        if (_viewModel.Config.Groups.Count == 0) _viewModel.Config.Groups.Add(new Group { Name = "常用" });
        _viewModel.SelectedGroup = _viewModel.Config.Groups.ElementAtOrDefault(Math.Min(index, _viewModel.Config.Groups.Count - 1));
        _viewModel.RefreshGroups();
        _viewModel.Save();
        RefreshEmptyState();
    }

    private ContextMenu BuildGroupContextMenu(Group group)
    {
        var contextMenu = new ContextMenu
        {
            Style = (Style)FindResource("LauncherContextMenu"),
        };

        contextMenu.Closed += LauncherContextMenu_Closed;

        var menuItemStyle = (Style)FindResource("LauncherMenuItem");
        var renameItem = new MenuItem { Header = "修改名称", Tag = group, Style = menuItemStyle };
        renameItem.Click += RenameGroupMenu_Click;
        var deleteItem = new MenuItem { Header = "删除分组", Tag = group, Style = menuItemStyle };
        deleteItem.Click += DeleteGroupMenu_Click;

        var sortMenu = new MenuItem { Header = "排序", Style = menuItemStyle };
        var customSortItem = new MenuItem
        {
            Header = "自定义排序",
            Tag = group,
            Style = menuItemStyle,
            IsCheckable = true,
            IsChecked = group.SortMode != "frequency",
        };
        customSortItem.Click += SetGroupCustomSort_Click;

        var frequencySortItem = new MenuItem
        {
            Header = "使用频率排序",
            Tag = group,
            Style = menuItemStyle,
            IsCheckable = true,
            IsChecked = group.SortMode == "frequency",
        };
        frequencySortItem.Click += SetGroupFrequencySort_Click;
        sortMenu.Items.Add(customSortItem);
        sortMenu.Items.Add(frequencySortItem);

        contextMenu.Items.Add(sortMenu);
        contextMenu.Items.Add(renameItem);
        contextMenu.Items.Add(deleteItem);
        return contextMenu;
    }

    private void SetGroupCustomSort_Click(object sender, RoutedEventArgs e)
    {
        SetGroupSortMode(sender, "custom");
    }

    private void SetGroupFrequencySort_Click(object sender, RoutedEventArgs e)
    {
        SetGroupSortMode(sender, "frequency");
    }

    private void SetGroupSortMode(object sender, string sortMode)
    {
        if (sender is not MenuItem { Tag: Group group } || group.SortMode == sortMode)
        {
            return;
        }

        group.SortMode = sortMode;
        _viewModel.RefreshVisibleItems();
        _viewModel.Save();
        _viewModel.StatusText = sortMode == "frequency" ? "已按使用频率排序" : "已切换为自定义排序";
    }

    private void RenameGroupMenu_Click(object sender, RoutedEventArgs e)
    {
        if (sender is MenuItem { Tag: Group group })
        {
            RenameGroup(group);
        }
    }

    private void DeleteGroupMenu_Click(object sender, RoutedEventArgs e)
    {
        if (sender is MenuItem { Tag: Group group })
        {
            DeleteGroup(group);
        }
    }

    private void LauncherContextMenu_Closed(object? sender, RoutedEventArgs e)
    {
        _isContextMenuActivationPending = false;
        _openContextMenus = Math.Max(0, _openContextMenus - 1);
    }

    private void AddItem_Click(object sender, RoutedEventArgs e)
    {
        if (_viewModel.SelectedGroup is null)
        {
            MessageBox.Show("请先创建或选择一个分组。", "无法添加项目", MessageBoxButton.OK, MessageBoxImage.Information);
            return;
        }

        var dialog = new Views.EditItemWindow(string.Empty, string.Empty, "添加项目") { Owner = this };
        if (!ShowPanelDialog(dialog))
        {
            return;
        }

        if (_viewModel.SelectedGroup.Items.Any(item => string.Equals(item.Path, dialog.ItemPath, StringComparison.OrdinalIgnoreCase)))
        {
            MessageBox.Show("当前分组已经包含该项目。", "无法添加项目", MessageBoxButton.OK, MessageBoxImage.Information);
            return;
        }

        var item = new LauncherItem { Name = dialog.ItemName, Path = dialog.ItemPath, Aliases = dialog.ItemAliases };
        _viewModel.SelectedGroup.Items.Add(item);
        _viewModel.RefreshVisibleItems();
        _viewModel.Save();
        RefreshEmptyState();
    }

    private void EditSelectedItem_Click(object sender, RoutedEventArgs e)
    {
        if (_viewModel.SelectedGroup is null || ItemList.SelectedItem is not LauncherItem item)
        {
            return;
        }

        if (FindOwner(item) is not { } owner) return;
        var dialog = new Views.EditItemWindow(item.Name, item.Path, "编辑项目", item.Aliases) { Owner = this };
        if (!ShowPanelDialog(dialog))
        {
            return;
        }

        if (owner.Items.Any(existing => existing != item && string.Equals(existing.Path, dialog.ItemPath, StringComparison.OrdinalIgnoreCase)))
        {
            MessageBox.Show("当前分组已经包含该项目。", "无法保存", MessageBoxButton.OK, MessageBoxImage.Information);
            return;
        }

        var oldPath = item.Path;
        item.Aliases = dialog.ItemAliases;
        item.Name = dialog.ItemName;
        item.Path = dialog.ItemPath;
        item.IconImage = null;
        _iconService.Invalidate(oldPath);
        _iconService.Invalidate(item.Path);
        _viewModel.RefreshVisibleItems();
        _viewModel.Save();
    }

    private void RenameSelectedItem_Click(object sender, RoutedEventArgs e)
    {
        if (_viewModel.SelectedGroup is null || ItemList.SelectedItem is not LauncherItem item)
        {
            return;
        }

        var dialog = new Views.EditItemWindow(item.Name, item.Path, "编辑名称", item.Aliases) { Owner = this };
        if (!ShowPanelDialog(dialog))
        {
            return;
        }

        item.Name = dialog.ItemName;
        item.Aliases = dialog.ItemAliases;
        _viewModel.RefreshVisibleItems();
        _viewModel.Save();
    }

    private void RemoveSelectedItem_Click(object sender, RoutedEventArgs e)
    {
        if (_viewModel.SelectedGroup is null || ItemList.SelectedItem is not LauncherItem item)
        {
            return;
        }

        RemoveEntry(item);
    }

    private void DeleteItem_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not Button { DataContext: LauncherItem item } || _viewModel.SelectedGroup is not { } group)
        {
            return;
        }

        RemoveEntry(item);
    }

    private void ItemDeleteButton_PreviewMouseDoubleClick(object sender, MouseButtonEventArgs e) => e.Handled = true;

    private void ItemList_DragOver(object sender, DragEventArgs e)
    {
        if (e.Data.GetDataPresent(DataFormats.FileDrop))
        {
            e.Effects = IsSearching || _viewModel.SelectedGroup is null ? DragDropEffects.None : DragDropEffects.Copy;
            if (e.Effects == DragDropEffects.Copy) ShowDropHint($"松开添加到「{_viewModel.SelectedGroupName}」");
            e.Handled = true;
            return;
        }

        if (_isEditMode && _dragDropCoordinator.IsActive &&
            CanReorderSelectedGroup() &&
            e.Data.GetData(typeof(LauncherItem)) is LauncherItem)
        {
            Point position = e.GetPosition(ItemList);
            UpdateDragGhost(e.GetPosition(this));
            AutoScrollDuringDrag(position);
            var update = UpdateDragOrder(e);
            ShowDropHint($"「{_viewModel.SelectedGroupName}」 · 第 {update.TargetIndex + 1} 位");
            e.Effects = DragDropEffects.Move;
            e.Handled = true;
            return;
        }

        e.Effects = DragDropEffects.None;
        e.Handled = true;
    }

    private void ItemList_Drop(object sender, DragEventArgs e)
    {
        ClearDropHint();
        _groupSwitchCoordinator.EndDrag();
        if (IsSearching || _viewModel.SelectedGroup is null)
        {
            return;
        }

        if (_isEditMode && _dragDropCoordinator.IsActive &&
            CanReorderSelectedGroup() &&
            e.Data.GetData(typeof(LauncherItem)) is LauncherItem)
        {
            UpdateDragOrder(e);
            _dragDropCoordinator.Drop(
                _dragDropCoordinator.Generation,
                _viewModel.SelectedGroup,
                _viewModel.VisibleItems,
                _viewModel.VisibleItems.Count);
            _draggedItem = null;
            RefreshEmptyState();
            return;
        }

        if (!e.Data.GetDataPresent(DataFormats.FileDrop) || e.Data.GetData(DataFormats.FileDrop) is not string[] paths)
        {
            return;
        }

        AddPickedPaths(paths);
    }

    private void AddPickedPaths(string[] paths)
    {
        int addedCount = AddPathsToSelectedGroup(paths);
        if (addedCount > 0)
        {
            _viewModel.RefreshVisibleItems();
            _viewModel.Save();
            RefreshEmptyState();
        }
        _viewModel.StatusText = addedCount == 0 ? "没有可添加的新项目" : $"已添加 {addedCount} 个项目";
    }

    private void ItemList_PreviewMouseMove(object sender, MouseEventArgs e)
    {
        if (!_isEditMode || e.LeftButton != MouseButtonState.Pressed ||
            _draggedItem is null || !_dragDropCoordinator.IsActive)
        {
            return;
        }

        Point position = e.GetPosition(ItemList);
        if (Math.Abs(position.X - _dragStartPoint.X) < SystemParameters.MinimumHorizontalDragDistance &&
            Math.Abs(position.Y - _dragStartPoint.Y) < SystemParameters.MinimumVerticalDragDistance)
        {
            return;
        }

        ShowDragGhost(_draggedItem, e.GetPosition(this));
        try
        {
            DragDrop.DoDragDrop(ItemList, new DataObject(typeof(LauncherItem), _draggedItem), DragDropEffects.Move);
        }
        finally
        {
            _groupSwitchCoordinator.EndDrag();
            _dragDropCoordinator.Cancel(_dragDropCoordinator.Generation);
            CloseDragGhost();
            ClearDropHint();
            _draggedItem = null;
        }
    }

    private void ItemList_PreviewMouseLeftButtonUp(object sender, MouseButtonEventArgs e)
    {
        _groupSwitchCoordinator.EndDrag();
        _dragDropCoordinator.Cancel(_dragDropCoordinator.Generation);
        _draggedItem = null;

        if (!_isEditMode && _viewModel.Settings.OpenItemsOnSingleClick &&
            GetParent<ListBoxItem>(e.OriginalSource as DependencyObject)?.DataContext is LauncherItem item)
        {
            ItemList.SelectedItem = item;
            LaunchSelectedItem();
        }
    }

    private bool CanReorderSelectedGroup() =>
        _viewModel.SelectedGroup is not null &&
        string.IsNullOrWhiteSpace(_viewModel.SearchText) &&
        !string.Equals(_viewModel.SelectedGroup.SortMode, "frequency", StringComparison.Ordinal);

    private LauncherDragUpdate UpdateDragOrder(DragEventArgs e)
    {
        if (_viewModel.SelectedGroup is not { } targetGroup)
        {
            return default;
        }

        if (_wrapPanel is not null)
        {
            Point point = e.GetPosition(_wrapPanel);
            Point logicalPoint = new(
                point.X + _wrapPanel.HorizontalOffset,
                point.Y + _wrapPanel.VerticalOffset);
            int columns = Math.Max(1, _wrapPanel.RealizedRange.Columns);
            var layout = new VirtualizingWrapLayout(
                _wrapPanel.ItemWidth,
                _wrapPanel.ItemHeight,
                _wrapPanel.HorizontalSpacing,
                _wrapPanel.VerticalSpacing,
                _wrapPanel.BufferRows);
            return _dragDropCoordinator.Update(
                _dragDropCoordinator.Generation,
                targetGroup,
                _viewModel.VisibleItems,
                logicalPoint,
                layout,
                columns);
        }

        int visibleIndex;
        if (FindAncestor<ListBoxItem>(e.OriginalSource as DependencyObject) is { DataContext: LauncherItem targetItem } container)
        {
            visibleIndex = _viewModel.VisibleItems.IndexOf(targetItem);
            if (e.GetPosition(container).Y > container.ActualHeight / 2)
            {
                visibleIndex++;
            }
        }
        else
        {
            visibleIndex = _viewModel.VisibleItems.Count;
        }

        return _dragDropCoordinator.Update(
            _dragDropCoordinator.Generation,
            targetGroup,
            _viewModel.VisibleItems,
            visibleIndex);
    }

    private void AutoScrollDuringDrag(Point position)
    {
        var delta = position.Y < DragAutoScrollEdge
            ? -DragAutoScrollStep
            : position.Y > ItemList.ActualHeight - DragAutoScrollEdge
                ? DragAutoScrollStep
                : 0;
        if (delta == 0)
        {
            return;
        }

        if (_wrapPanel is not null)
        {
            _wrapPanel.SetVerticalOffset(_wrapPanel.VerticalOffset + delta);
            return;
        }

        _itemScrollViewer?.ScrollToVerticalOffset(Math.Max(0, _itemScrollViewer.VerticalOffset + delta));
    }

    private void ShowDragGhost(LauncherItem item, Point position)
    {
        _dragGhost = new Popup
        {
            AllowsTransparency = true,
            IsHitTestVisible = false,
            PlacementTarget = this,
            Placement = PlacementMode.Relative,
            Child = new Border
            {
                Width = 82,
                Padding = new Thickness(8, 6, 8, 7),
                Background = new SolidColorBrush(Color.FromRgb(51, 58, 72)),
                BorderBrush = (Brush)FindResource("DragIndicatorBrush"),
                BorderThickness = new Thickness(1),
                CornerRadius = new CornerRadius(9),
                Opacity = 1,
                Child = new StackPanel
                {
                    Children =
                    {
                        new Image { Source = item.IconImage as System.Windows.Media.ImageSource, Width = 34, Height = 34, HorizontalAlignment = HorizontalAlignment.Center },
                        new TextBlock { Text = item.Name, MaxWidth = 66, Margin = new Thickness(0, 5, 0, 0), FontSize = 11, Foreground = Brushes.White, TextAlignment = TextAlignment.Center, TextTrimming = TextTrimming.CharacterEllipsis }
                    }
                }
            },
            IsOpen = true
        };
        UpdateDragGhost(position);
    }

    private void UpdateDragGhost(Point position)
    {
        if (_dragGhost is not null)
        {
            _dragGhost.HorizontalOffset = position.X + 14;
            _dragGhost.VerticalOffset = position.Y + 14;
        }
    }

    private void CloseDragGhost()
    {
        if (_dragGhost is not null)
        {
            _dragGhost.IsOpen = false;
            _dragGhost = null;
        }
    }

    private void MoveItemWithCoordinator(
        LauncherItem item,
        Group sourceGroup,
        Group targetGroup,
        int targetIndex)
    {
        long generation = _dragDropCoordinator.Begin(item, sourceGroup, isFiltering: false);
        _dragDropCoordinator.Drop(generation, targetGroup, targetGroup.Items, targetIndex);
        RefreshEmptyState();
    }

    private int AddPathsToSelectedGroup(IEnumerable<string> paths)
    {
        if (_viewModel.SelectedGroup is null)
        {
            return 0;
        }

        var addedCount = 0;
        foreach (var sourcePath in paths.Where(path => File.Exists(path) || Directory.Exists(path)))
        {
            var resolvedPath = _shortcutService.ResolveTargetPath(sourcePath);
            // 资源管理器导航树/面包屑拖出的文件夹路径可能带尾部反斜杠，先归一化再去重与取名。
            var path = ItemNaming.NormalizePath(resolvedPath);
            var isDirectory = Directory.Exists(path);
            if (_viewModel.SelectedGroup.Items.Any(item =>
                    string.Equals(ItemNaming.NormalizePath(item.Path), path, StringComparison.OrdinalIgnoreCase)))
            {
                continue;
            }

            var item = new LauncherItem
            {
                Name = ItemNaming.FromPath(path, isDirectory),
                Path = path,
            };
            _viewModel.SelectedGroup.Items.Insert(0, item);
            addedCount++;
        }

        return addedCount;
    }

    private string GetUniqueGroupName(string initialName)
    {
        if (_viewModel.Config.Groups.All(group => !string.Equals(group.Name, initialName, StringComparison.CurrentCultureIgnoreCase)))
        {
            return initialName;
        }

        var suffix = 2;
        while (_viewModel.Config.Groups.Any(group => string.Equals(group.Name, $"{initialName} {suffix}", StringComparison.CurrentCultureIgnoreCase)))
        {
            suffix++;
        }

        return $"{initialName} {suffix}";
    }
}
