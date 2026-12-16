using System.IO;
using System.Windows;
using FlickD.Desktop.Services;


namespace FlickD.Desktop.Views;

public partial class EditItemWindow : Window
{
    public EditItemWindow(string name, string path, string title, string? aliases = null)
    {
        InitializeComponent();
        Title = title;
        NameTextBox.Text = name;
        PathTextBox.Text = path;
        AliasesTextBox.Text = aliases ?? string.Empty;
        Loaded += (_, _) =>
        {
            NameTextBox.Focus();
            NameTextBox.SelectAll();
        };
    }

    public string ItemName => NameTextBox.Text.Trim();
    public string ItemPath => PathTextBox.Text.Trim();
    public string ItemAliases => string.Join(", ", WorkspaceSearch.SplitAliases(AliasesTextBox.Text)
        .Distinct(StringComparer.OrdinalIgnoreCase));

    private void DialogHeader_MouseLeftButtonDown(object sender, System.Windows.Input.MouseButtonEventArgs e)
    {
        // 标题栏拖拽不拦截关闭按钮等可交互控件。
        if (e.OriginalSource is System.Windows.Controls.Button)
        {
            return;
        }

        if (e.ButtonState == System.Windows.Input.MouseButtonState.Pressed)
        {
            DragMove();
        }
    }

    private void Close_Click(object sender, RoutedEventArgs e) => Close();

    private void Browse_Click(object sender, RoutedEventArgs e)
    {
        var picker = new Microsoft.Win32.OpenFileDialog
        {
            Title = "选择程序、快捷方式或文件",
            CheckFileExists = true,
        };
        if (picker.ShowDialog(this) != true)
        {
            return;
        }

        PathTextBox.Text = picker.FileName;
        if (string.IsNullOrWhiteSpace(NameTextBox.Text))
        {
            NameTextBox.Text = ItemNaming.FromPath(picker.FileName, isDirectory: false);
        }
    }

    private void Confirm_Click(object sender, RoutedEventArgs e)
    {
        if (string.IsNullOrWhiteSpace(ItemName))
        {
            System.Windows.MessageBox.Show("显示名称不能为空。", "无法保存", System.Windows.MessageBoxButton.OK, System.Windows.MessageBoxImage.Information);
            NameTextBox.Focus();
            return;
        }

        if (string.IsNullOrWhiteSpace(ItemPath) || (!File.Exists(ItemPath) && !Directory.Exists(ItemPath)))
        {
            System.Windows.MessageBox.Show("请选择有效的文件或目录。", "无法保存", System.Windows.MessageBoxButton.OK, System.Windows.MessageBoxImage.Information);
            PathTextBox.Focus();
            return;
        }

        DialogResult = true;
    }
}
