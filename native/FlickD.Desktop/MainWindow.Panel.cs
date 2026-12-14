using System.IO;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Threading;
using FlickD.Desktop.Services;
using FlickD.Desktop.Models;
using Microsoft.Win32;

namespace FlickD.Desktop;

public partial class MainWindow
{
    private readonly DispatcherTimer _feedbackTimer = new() { Interval = TimeSpan.FromSeconds(6) };
    private readonly Stack<RemovedEntry> _removals = new();
    private string? _dropHint;
    private bool IsSearching => !string.IsNullOrWhiteSpace(_viewModel.SearchText);
    private bool KeepPanelOpen => _isEditMode || _isModalOperationActive || NewGroupOverlay.IsVisible ||
        _settingsWindow?.IsVisible == true || OwnedWindows.Cast<Window>().Any(w => w.IsVisible);

    private void InitializePanel()
    {
        _feedbackTimer.Tick += (_, _) =>
        {
            _feedbackTimer.Stop();
            UpdatePanelChrome();
        };
        _viewModel.PropertyChanged += (_, args) =>
        {
            if (args.PropertyName != nameof(_viewModel.StatusText)) return;
            _feedbackTimer.Stop();
            if (_viewModel.StatusText is not ("就绪" or "已保存" or "已隐藏到系统托盘")) _feedbackTimer.Start();
            UpdatePanelChrome();
        };
    }

    private void UpdatePanelChrome()
    {
        ClearQuery.Visibility = SearchBox.Text.Length > 0 ? Visibility.Visible : Visibility.Collapsed;
        AddEntry.Visibility = EditToggle.Visibility = IsSearching ? Visibility.Collapsed : Visibility.Visible;
        var count = _viewModel.VisibleItems.Count;
        PanelStatus.Text = _dropHint ?? (_feedbackTimer.IsEnabled ? _viewModel.StatusText :
            IsSearching ? $"{count} 个结果   ·   ↑↓ 选择   Enter 打开   Esc 返回" :
            _isEditMode ? "整理中 · 拖到分组可移动项目" : $"{count} 个项目");
        while (_removals.TryPeek(out var top) && !_viewModel.Config.Groups.Contains(top.Group)) _removals.Pop();
        UndoRemoval.Visibility = _removals.TryPeek(out var entry) ? Visibility.Visible : Visibility.Collapsed;
        UndoRemoval.ToolTip = entry is null ? null : $"恢复「{entry.Item.DisplayName}」到「{entry.Group.Name}」";
    }

    private void Panel_PreviewKeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key != Key.Escape || _openContextMenus > 0 || _isModalOperationActive || _dragGhost != null) return;
        e.Handled = true;
        if (NewGroupOverlay.IsVisible) CloseNewGroupOverlay();
        else if (SearchBox.Text.Length > 0) ClearQuery_Click(sender, e);
        else if (_isEditMode) SetEditMode(false, null);
        else if (_settingsWindow?.IsVisible == true) _settingsWindow.Activate();
        else Hide();
    }

    private void ClearQuery_Click(object sender, RoutedEventArgs e)
    {
        SearchBox.Clear();
        FocusSearch();
    }

    private bool ShowPanelDialog(Window dialog)
    {
        _isModalOperationActive = true;
        try { return dialog.ShowDialog() == true; }
        finally { _isModalOperationActive = false; }
    }

    private MenuItem ActionItem(string label, RoutedEventHandler click)
    {
        var entry = new MenuItem { Header = label, Style = (Style)FindResource("LauncherMenuItem") };
        entry.Click += click;
        return entry;
    }

    private void OpenPanelMenu(object sender, params MenuItem[] entries)
    {
        var menu = new ContextMenu
        {
            PlacementTarget = (Button)sender, Placement = PlacementMode.Top,
            Style = (Style)FindResource("LauncherContextMenu")
        };
        foreach (var entry in entries) menu.Items.Add(entry);
        menu.Opened += GroupContextMenu_Opened;
        menu.Closed += LauncherContextMenu_Closed;
        menu.IsOpen = true;
    }

    private void AddMenu_Click(object sender, RoutedEventArgs e)
    {
        var group = ActionItem("新建分组…", AddGroup_Click);
        var import = ActionItem("导入清单…", ImportManifest_Click);
        if (_viewModel.SelectedGroup is null) OpenPanelMenu(sender, group, import);
        else OpenPanelMenu(sender, ActionItem("添加应用或文件…", (_, _) => PickEntries(false)),
            ActionItem("添加文件夹…", (_, _) => PickEntries(true)), ActionItem("手动填写名称与路径…", AddItem_Click), group, import);
    }

    private void PickEntries(bool folder)
    {
        _isModalOperationActive = true;
        try
        {
            if (folder)
            {
                var picker = new OpenFolderDialog { Multiselect = true, Title = "添加文件夹" };
                if (picker.ShowDialog(this) == true) AddPickedPaths(picker.FolderNames);
            }
            else
            {
                var picker = new OpenFileDialog { Multiselect = true, Title = "添加应用或文件", DereferenceLinks = false };
                if (picker.ShowDialog(this) == true) AddPickedPaths(picker.FileNames);
            }
        }
        finally { _isModalOperationActive = false; FocusSearch(); }
    }

    private void MoreMenu_Click(object sender, RoutedEventArgs e)
    {
        var recent = new MenuItem { Header = "最近使用", Style = (Style)FindResource("LauncherMenuItem") };
        foreach (var match in WorkspaceSearch.Recent(_viewModel.Config, 10))
        {
            recent.Items.Add(ActionItem($"{match.Item.DisplayName} · {match.Group.Name}", (_, _) =>
            {
                ClearItemSelection();
                LaunchEntry(match.Item);
            }));
        }
        recent.IsEnabled = !_isEditMode && recent.Items.Count > 0;
        OpenPanelMenu(sender, recent, ActionItem("截图与取字", (_, _) => Dispatcher.BeginInvoke(DispatcherPriority.ContextIdle, ShowScreenshotCrop)),
            ActionItem("隐藏面板", HideWindow_Click));
    }

    private void OpenContainingFolder(LauncherItem item)
    {
        try
        {
            var folder = Path.GetDirectoryName(item.Path);
            if (!Directory.Exists(folder)) { _viewModel.StatusText = "找不到所在文件夹"; return; }
            _launcherService.Open(folder);
        }
        catch (Exception ex) { _viewModel.StatusText = $"无法打开所在文件夹：{ex.Message}"; }
    }

    private Group? FindOwner(LauncherItem item) => _viewModel.Config.Groups.FirstOrDefault(g => g.Items.Contains(item));

    internal sealed record RemovedEntry(Group Group, LauncherItem Item, int Index)
    {
        public bool TryRestore(IEnumerable<Group> groups)
        {
            if (!groups.Contains(Group) || Group.Items.Any(i => i.Id == Item.Id ||
                string.Equals(ItemNaming.NormalizePath(i.Path), ItemNaming.NormalizePath(Item.Path), StringComparison.OrdinalIgnoreCase))) return false;
            Group.Items.Insert(Math.Min(Index, Group.Items.Count), Item);
            return true;
        }
    }

    private void RemoveEntry(LauncherItem item)
    {
        if (FindOwner(item) is not { } group) return;
        var entry = new RemovedEntry(group, item, group.Items.IndexOf(item));
        group.Items.RemoveAt(entry.Index);
        try { _viewModel.Save(); }
        catch (Exception ex)
        {
            group.Items.Insert(entry.Index, item);
            _viewModel.StatusText = $"移除失败：{ex.Message}";
            return;
        }
        _removals.Push(entry);
        _viewModel.RefreshVisibleItems();
        _viewModel.StatusText = $"已从「{group.Name}」移除 {item.DisplayName}";
    }

    private void UndoRemoval_Click(object sender, RoutedEventArgs e)
    {
        if (!_removals.TryPop(out var entry)) return;
        if (!entry.TryRestore(_viewModel.Config.Groups))
        {
            _viewModel.StatusText = "原分组已移除或已存在相同项目";
            UpdatePanelChrome();
            return;
        }
        try { _viewModel.Save(); }
        catch (Exception ex)
        {
            entry.Group.Items.Remove(entry.Item);
            _removals.Push(entry);
            _viewModel.StatusText = $"恢复失败：{ex.Message}";
            return;
        }
        _viewModel.RefreshVisibleItems();
        _viewModel.StatusText = $"已恢复到「{entry.Group.Name}」";
    }

    private void ShowDropHint(string hint)
    {
        if (_dropHint == hint) return;
        _dropHint = hint;
        DropOutline.Visibility = Visibility.Visible;
        PanelStatus.Text = hint;
    }

    private void Panel_DragLeave(object sender, DragEventArgs e) => ClearDropHint();

    private void ClearDropHint()
    {
        _dropHint = null;
        DropOutline.Visibility = Visibility.Collapsed;
        UpdatePanelChrome();
    }
}
