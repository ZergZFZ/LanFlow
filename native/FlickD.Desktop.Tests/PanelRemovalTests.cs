using FlickD.Desktop.Models;
using Xunit;

namespace FlickD.Desktop.Tests;

public class PanelRemovalTests
{
    [Fact]
    public void UndoRestoresOriginalEntryAtItsIndexWithoutOverwritingLaterChanges()
    {
        var group = new Group { Items = [new() { Path = "a" }, new() { Path = "c" }] };
        var item = new LauncherItem { Path = "b", UseCount = 9 };
        var entry = new MainWindow.RemovedEntry(group, item, 1);
        Assert.True(entry.TryRestore([group]));
        Assert.Same(item, group.Items[1]);
        Assert.Equal("c", group.Items[2].Path);
        Assert.False(entry.TryRestore([group]));
    }

    [Fact]
    public void UndoRejectsDetachedGroupAndDuplicatePath()
    {
        var group = new Group();
        var entry = new MainWindow.RemovedEntry(group, new LauncherItem { Path = @"D:\app.exe" }, 3);
        Assert.False(entry.TryRestore([new Group { Id = group.Id }]));
        group.Items.Add(new LauncherItem { Path = @"d:\APP.exe" });
        Assert.False(entry.TryRestore([group]));
        Assert.Single(group.Items);
    }
}
