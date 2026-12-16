using System.Linq;
using FlickD.Desktop.Models;
using FlickD.Desktop.Presentation;
using Xunit;

namespace FlickD.Desktop.Tests;

public class SettingsWindowViewModelTests
{
    [Fact]
    public void CategoriesMatchNavigationOrder()
    {
        var vm = new SettingsWindowViewModel(new SettingsPreviewSession(new Settings()));
        Assert.Equal(new[] { "常规", "外观", "布局与分组", "操作与快捷键", "截图与取字", "数据与维护", "关于" },
            vm.Categories.Select(category => category.Title));
        Assert.Equal("general", vm.SelectedCategory.Id);
    }

    [Theory]
    [InlineData("compact")]
    [InlineData("spacious")]
    public void DensityIsInferredAndCustomChangesAreCancellable(string preset)
    {
        var original = new Settings { ShowItemTitle = false };
        var vm = new SettingsWindowViewModel(new SettingsPreviewSession(original));
        Assert.Equal("standard", vm.CurrentDensity);
        vm.ApplyDensity(preset);
        Assert.Equal(preset, vm.CurrentDensity);
        Assert.NotEqual(original.CardWidth, vm.Working.CardWidth);
        Assert.False(vm.Working.ShowItemTitle);
        var reopened = new SettingsWindowViewModel(new SettingsPreviewSession(vm.Apply()));
        Assert.Equal(preset, reopened.CurrentDensity);
        vm.UpdateContinuousSetting("rowSpacing", 17);
        Assert.Equal("custom", vm.CurrentDensity);
        Assert.Equal(original.CardWidth, vm.Cancel().CardWidth);
        reopened.ApplyDensity("standard");
        Assert.Equal("standard", reopened.CurrentDensity);
    }
}
