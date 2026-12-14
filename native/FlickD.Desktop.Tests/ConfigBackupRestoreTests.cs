using System;
using System.IO;
using FlickD.Desktop.Models;
using FlickD.Desktop.Services;
using Xunit;

namespace FlickD.Desktop.Tests;

public sealed class ConfigBackupRestoreTests : IDisposable
{
    private readonly DirectoryInfo _root = Directory.CreateTempSubdirectory("FlickD-restore-");

    [Fact]
    public void RestoresReviewedSnapshotAndSurvivesOldSessionSave()
    {
        var locator = new ConfigLocationService(_root.FullName);
        var store = new ConfigStore(configDirectory: locator.DefaultDirectory);
        var maintenance = new SettingsMaintenanceService(store, new ConfigMigrationService(locator), locator);
        var config = new AppConfig { ConfigVersion = AppConfig.CurrentVersion };
        config.Groups.Add(new Group { Name = "恢复前的快照", Items = { new LauncherItem { Path = "example.exe" } } });
        store.Save(config);
        var backup = maintenance.CreateBackup();
        var restore = ConfigBackupRestore.Inspect(backup);
        Assert.Equal(1, restore.ItemCount);
        File.SetAttributes(backup, FileAttributes.Normal);
        File.WriteAllText(backup, "{}");
        config.Groups[0].Name = "恢复当时";
        store.Save(config);
        var oldBytes = File.ReadAllBytes(store.ConfigPath);
        var result = restore.Restore(maintenance);
        Assert.Equal(oldBytes, File.ReadAllBytes(result.SafetyCopy!));
        Assert.Equal(oldBytes, File.ReadAllBytes(store.ConfigPath));
        config.Groups.Clear();
        store.Save(config);
        var next = new ConfigLocationService(_root.FullName).Resolve();
        Assert.Equal(result.RestoredPath, next.ConfigPath);
        Assert.Equal("恢复前的快照", Assert.Single(new ConfigStore(configDirectory: next.DirectoryPath).Load().Groups).Name);
    }

    [Theory]
    [InlineData("{")]
    [InlineData("null")]
    [InlineData("{}")]
    [InlineData("{\"groups\":[],\"settings\":{},\"configVersion\":900}")]
    [InlineData("{\"groups\":[],\"Groups\":null,\"settings\":{}}")]
    [InlineData("{\"groups\":[null],\"settings\":{}}")]
    [InlineData("{\"groups\":[{\"items\":[null]}],\"settings\":{}}")]
    public void InvalidInputIsNeverRewritten(string json)
    {
        var path = Path.Combine(_root.FullName, "snapshot.json");
        File.WriteAllText(path, json);
        Assert.Throws<InvalidDataException>(() => ConfigBackupRestore.Inspect(path));
        Assert.Equal(json, File.ReadAllText(path));
    }

    public void Dispose()
    {
        foreach (var file in _root.EnumerateFiles("*", SearchOption.AllDirectories)) file.IsReadOnly = false;
        _root.Delete(recursive: true);
    }
}
