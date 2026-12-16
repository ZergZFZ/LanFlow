using System;
using System.Windows;
using FlickD.Desktop.Services;
using Microsoft.Win32;

namespace FlickD.Desktop.Views;

public partial class SettingsWindow
{
    private void RestoreBackup_Click(object sender, RoutedEventArgs e)
    {
        if (_maintenanceService is null) return;
        if (_viewModel.HasChanges)
        {
            ConfigLocationStatusText.Text = "请先保存或取消当前设置修改，再恢复备份。";
            return;
        }
        try
        {
            var picker = new OpenFileDialog
            {
                Title = "选择可信的 FlickD 备份",
                Filter = "FlickD 备份|FlickD-backup-v1-*.json|JSON 配置|*.json",
                InitialDirectory = _maintenanceService.ConfigDirectory,
            };
            if (picker.ShowDialog(this) != true) return;
            var backup = ConfigBackupRestore.Inspect(picker.FileName);
            if (MessageBox.Show(this,
                $"恢复 {backup.GroupCount} 个分组、{backup.ItemCount} 个启动项及全部偏好设置？\n\n" +
                "备份可能包含命令和快捷键，请仅使用可信来源。不会恢复外部文件或程序。\n" +
                "将保留原配置并备份已保存的数据，在新目录恢复。下次启动切换，取消设置不会撤销此操作。",
                "从备份恢复", MessageBoxButton.YesNo, MessageBoxImage.Warning, MessageBoxResult.No) != MessageBoxResult.Yes) return;
            var result = backup.Restore(_maintenanceService);
            RefreshConfigLocationPanel();
            ConfigLocationStatusText.Text = "恢复完成，请从托盘退出并重启。重启前的更改只写入旧配置。" +
                (result.SafetyCopy == null ? string.Empty : $"\n原配置备份：{result.SafetyCopy}");
        }
        catch (Exception ex)
        {
            ConfigLocationStatusText.Text = "恢复失败：" + ex.Message;
        }
    }
}
