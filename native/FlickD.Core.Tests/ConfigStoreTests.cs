using FlickD.Desktop.Models;
using FlickD.Desktop.Services;

namespace FlickD.Core.Tests;

public sealed class ConfigStoreTests : IDisposable
{
    private readonly string _tempDirectory = Path.Combine(Path.GetTempPath(), "FlickD.ConfigStoreTests", Guid.NewGuid().ToString("N"));

    public ConfigStoreTests() => Directory.CreateDirectory(_tempDirectory);

    [Fact]
    public void Save_ReplacesTheWholeConfigurationAndLeavesNoTemporaryFile()
    {
        var store = new ConfigStore("Alt+Space", _tempDirectory);
        store.Save(new AppConfig { Groups = [new Group { Id = "first", Name = "旧分组" }] });

        store.Save(new AppConfig
        {
            Groups = [new Group { Id = "second", Name = "新分组" }],
            Settings = new Settings { Hotkey = "Ctrl+Shift+L" },
        });

        var loaded = store.Load();
        Assert.Equal("second", Assert.Single(loaded.Groups).Id);
        Assert.Equal("新分组", loaded.Groups[0].Name);
        Assert.Equal("Ctrl+Shift+L", loaded.Settings.Hotkey);
        Assert.False(File.Exists(store.ConfigPath + ".tmp"));
        Assert.Equal([0x7B], File.ReadAllBytes(store.ConfigPath).Take(1).ToArray());
    }

    [Fact]
    public void Load_LegacyOpacityMigratesToWholeWindowWithoutChangingValue()
    {
        File.WriteAllText(Path.Combine(_tempDirectory, "config.json"), """
            { "settings": { "opacity": 0.72, "layoutMode": "tile" }, "groups": [] }
            """);

        var settings = new ConfigStore("Alt+Space", _tempDirectory).Load().Settings;

        Assert.Equal(SettingsOptionValues.TransparencyWholeWindow, settings.TransparencyMode);
        Assert.Equal(0.72, settings.WholeWindowOpacity, 3);
        Assert.Equal(0.85, settings.LayeredOpacity, 3);
        Assert.Equal(SettingsOptionValues.GridLayout, settings.LayoutMode);
    }

    [Fact]
    public void Load_MissingFileUsesLayeredEightyFivePercentDefaults()
    {
        var settings = new ConfigStore("Alt+Space", _tempDirectory).Load().Settings;

        Assert.Equal(SettingsOptionValues.TransparencyLayered, settings.TransparencyMode);
        Assert.Equal(0.85, settings.LayeredOpacity, 3);
        Assert.Equal(0.85, settings.WholeWindowOpacity, 3);
    }

    [Fact]
    public void Load_ClampsNewVisualSettings()
    {
        File.WriteAllText(Path.Combine(_tempDirectory, "config.json"), """
            { "settings": {
                "groupLabelSize": 2,
                "groupLabelFontSize": 99,
                "groupNavigationWidth": 999,
                "layeredOpacity": 0.1,
                "wholeWindowOpacity": 2.0
            }, "groups": [] }
            """);

        var settings = new ConfigStore("Alt+Space", _tempDirectory).Load().Settings;

        Assert.Equal(28, settings.GroupLabelSize);
        Assert.Equal(18, settings.GroupLabelFontSize);
        Assert.Equal(280, settings.GroupNavigationWidth);
        Assert.Equal(0.40, settings.LayeredOpacity, 3);
        Assert.Equal(1.00, settings.WholeWindowOpacity, 3);
    }
    [Theory]
    [InlineData("grid", "grid")]
    [InlineData("card", "card")]
    [InlineData("tile", "grid")]
    [InlineData("list", "grid")]
    [InlineData("", "grid")]
    [InlineData("unknown-mode", "grid")]
    public void Load_NormalizesSupportedAndLegacyLayoutModes(string input, string expected)
    {
        File.WriteAllText(
            Path.Combine(_tempDirectory, "config.json"),
            "{ \"settings\": { \"layoutMode\": \"" + input + "\" }, \"groups\": [] }");

        var layoutMode = new ConfigStore("Alt+Space", _tempDirectory).Load().Settings.LayoutMode;

        Assert.Equal(expected, layoutMode);
    }

    [Theory]
    [InlineData(250, 250)]
    [InlineData(0, 0)]
    [InlineData(500, 500)]
    [InlineData(-10, 0)]
    public void Load_ClampsGroupHoverDelayMsToValidRange(int input, int expected)
    {
        File.WriteAllText(
            Path.Combine(_tempDirectory, "config.json"),
            "{ \"settings\": { \"groupHoverDelayMs\": " + input + " }, \"groups\": [] }");

        var groupHoverDelayMs = new ConfigStore("Alt+Space", _tempDirectory).Load().Settings.GroupHoverDelayMs;

        Assert.Equal(expected, groupHoverDelayMs);
    }

    [Fact]
    public void Load_DefaultsGroupHoverDelayMsWhenMissing()
    {
        File.WriteAllText(
            Path.Combine(_tempDirectory, "config.json"),
            "{ \"settings\": {}, \"groups\": [] }");

        var groupHoverDelayMs = new ConfigStore("Alt+Space", _tempDirectory).Load().Settings.GroupHoverDelayMs;

        Assert.Equal(SettingsOptionValues.DefaultGroupHoverDelayMs, groupHoverDelayMs);
    }

    [Fact]
    public void Load_LegacyConfigWithoutSkinIdInfersFromTheme()
    {
        File.WriteAllText(
            Path.Combine(_tempDirectory, "config.json"),
            "{ \"settings\": { \"theme\": \"light\", \"themeProfile\": \"浅色\" }, \"groups\": [] }");

        var settings = new ConfigStore("Alt+Space", _tempDirectory).Load().Settings;

        Assert.Equal(ThemePresets.FluentLightId, settings.ThemeProfileId);
        Assert.False(settings.FollowSystemTheme);
    }

    [Fact]
    public void Load_LegacyCustomThemeNameBecomesSkinId()
    {
        File.WriteAllText(Path.Combine(_tempDirectory, "config.json"), """
            { "settings": {
                "theme": "custom",
                "themeProfile": "我的皮肤",
                "customThemes": [ { "name": "我的皮肤", "colors": { "panel": "#101010" } } ]
            }, "groups": [] }
            """);

        var settings = new ConfigStore("Alt+Space", _tempDirectory).Load().Settings;

        Assert.Equal("我的皮肤", settings.ThemeProfileId);
        Assert.Single(settings.CustomThemes);
        Assert.Null(settings.CustomThemes[0].Id);
        Assert.Null(settings.CustomThemes[0].Material);
    }

    [Fact]
    public void Load_UnknownSkinIdFallsBackToBuiltInByTheme()
    {
        File.WriteAllText(
            Path.Combine(_tempDirectory, "config.json"),
            "{ \"settings\": { \"theme\": \"dark\", \"themeProfileId\": \"gone-skin\" }, \"groups\": [] }");

        var settings = new ConfigStore("Alt+Space", _tempDirectory).Load().Settings;

        Assert.Equal(ThemePresets.FluentDarkId, settings.ThemeProfileId);
    }

    [Fact]
    public void Load_KeepsAcrylicTransparencyMode()
    {
        File.WriteAllText(
            Path.Combine(_tempDirectory, "config.json"),
            "{ \"settings\": { \"transparencyMode\": \"acrylic\", \"layeredOpacity\": 0.68 }, \"groups\": [] }");

        var settings = new ConfigStore("Alt+Space", _tempDirectory).Load().Settings;

        Assert.Equal(SettingsOptionValues.TransparencyAcrylic, settings.TransparencyMode);
        Assert.Equal(0.68, settings.LayeredOpacity, 3);
        Assert.Equal(0.68, settings.Opacity, 3);
    }

    [Fact]
    public void Load_EmptyItemNameIsRepairedFromPath()
    {
        var pictures = Path.Combine(_tempDirectory, "图片");
        Directory.CreateDirectory(pictures);
        var jsonPath = pictures.Replace("\\", "\\\\");
        File.WriteAllText(Path.Combine(_tempDirectory, "config.json"), $$"""
            { "groups": [ { "id": "g1", "name": "分组", "items": [
                { "id": "i1", "name": "", "path": "{{jsonPath}}\\" },
                { "id": "i2", "name": "保留", "path": "{{jsonPath}}" }
            ] } ] }
            """);

        var config = new ConfigStore("Alt+Space", _tempDirectory).Load();

        var items = Assert.Single(config.Groups).Items;
        Assert.Equal("图片", items[0].Name);
        Assert.Equal("保留", items[1].Name);
    }

    public void Dispose()
    {
        if (Directory.Exists(_tempDirectory)) Directory.Delete(_tempDirectory, true);
    }
}
