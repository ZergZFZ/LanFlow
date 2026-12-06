using System;
using System.IO;
using FlickD.Desktop.Models;
using FlickD.Desktop.Services;
using Xunit;

namespace FlickD.Core.Tests;

public sealed class ItemNamingTests : IDisposable
{
    private readonly string _root = Path.Combine(
        Path.GetTempPath(),
        "FlickD.ItemNamingTests",
        Guid.NewGuid().ToString("N"));

    public ItemNamingTests() => Directory.CreateDirectory(_root);

    public void Dispose()
    {
        try
        {
            Directory.Delete(_root, recursive: true);
        }
        catch
        {
            // 测试清理失败不影响断言结果。
        }
    }

    [Fact]
    public void FromPath_FolderWithTrailingSeparator_ReturnsFolderName()
    {
        var folder = Directory.CreateDirectory(Path.Combine(_root, "图片"));

        var name = ItemNaming.FromPath(folder.FullName + Path.DirectorySeparatorChar, isDirectory: true);

        Assert.Equal("图片", name);
    }

    [Fact]
    public void FromPath_DottedFolder_KeepsDotInName()
    {
        var folder = Directory.CreateDirectory(Path.Combine(_root, "v1.2"));

        var name = ItemNaming.FromPath(folder.FullName, isDirectory: true);

        Assert.Equal("v1.2", name);
    }

    [Fact]
    public void FromPath_File_StillDropsExtension()
    {
        var file = Path.Combine(_root, "report.final.pdf");
        File.WriteAllText(file, string.Empty);

        var name = ItemNaming.FromPath(file, isDirectory: false);

        Assert.Equal("report.final", name);
    }

    [Theory]
    [InlineData(@"C:\", "C:")]
    [InlineData(@"\\server\share\", "share")]
    public void FromPath_Roots_FallBackToNonEmptyName(string path, string expected)
    {
        Assert.Equal(expected, ItemNaming.FromPath(path, isDirectory: true));
    }

    [Theory]
    [InlineData(@"C:\Users\X\Pictures\", @"C:\Users\X\Pictures")]
    [InlineData(@"C:\Users\X\Pictures", @"C:\Users\X\Pictures")]
    [InlineData(@"C:\", @"C:\")]
    [InlineData(@"\\server\share\", @"\\server\share")]
    public void NormalizePath_TrimsOnlyTrailingSeparators(string path, string expected)
    {
        Assert.Equal(expected, ItemNaming.NormalizePath(path));
    }

    [Fact]
    public void DisplayName_EmptyName_UsesPlaceholderInsteadOfBlank()
    {
        Assert.Equal("未命名项目", new LauncherItem { Name = string.Empty, Path = @"C:\Temp" }.DisplayName);
        Assert.Equal("未命名项目", new LauncherItem { Name = "   ", Path = @"C:\Temp" }.DisplayName);
    }
}
