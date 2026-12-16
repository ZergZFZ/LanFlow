using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text.Json;
using FlickD.Desktop.Models;

namespace FlickD.Desktop.Services;

/// <summary>Hold exactly the bytes reviewed by the user. Never load an untrusted file via
/// ConfigStore.Load directly: its corruption recovery can move or replace the source.</summary>
public sealed class ConfigBackupRestore
{
    private readonly byte[] _bytes;
    public int GroupCount { get; }
    public int ItemCount { get; }

    private ConfigBackupRestore(byte[] bytes, AppConfig config)
    {
        _bytes = bytes;
        GroupCount = config.Groups.Count;
        ItemCount = config.Groups.Sum(group => group.Items.Count);
    }

    public static ConfigBackupRestore Inspect(string path)
    {
        using var file = File.OpenRead(path);
        if (file.Length is 0 or > 67108864)
            throw new InvalidDataException("备份为空或超过 64 MB。");
        var bytes = new byte[(int)file.Length];
        file.ReadExactly(bytes);
        try
        {
            using var document = JsonDocument.Parse(new MemoryStream(bytes));
            var root = document.RootElement;
            if (root.ValueKind != JsonValueKind.Object ||
                !root.TryGetProperty("groups", out var groups) || groups.ValueKind != JsonValueKind.Array ||
                !root.TryGetProperty("settings", out var settings) || settings.ValueKind != JsonValueKind.Object)
                throw new InvalidDataException("请选择完整的 FlickD 配置备份，而不是导入清单。");
            RejectDuplicateFields(root);
            foreach (var group in groups.EnumerateArray())
                if (group.ValueKind != JsonValueKind.Object || !group.TryGetProperty("items", out var items) ||
                    items.ValueKind != JsonValueKind.Array)
                    throw new InvalidDataException("备份中的分组缺少项目列表。");

            var config = ConfigDocumentSerializer.Deserialize(new MemoryStream(bytes));
            if (config.ConfigVersion is < 0 or > AppConfig.CurrentVersion)
                throw new InvalidDataException("当前 FlickD 不支持此备份版本。");
            if (config.Settings.CustomThemes?.Any(t => t is null || t.Colors is null) == true ||
                config.Groups.Any(g => string.IsNullOrWhiteSpace(g.Name) || g.Items.Any(i =>
                    i is null || string.IsNullOrWhiteSpace(i.Name) ||
                    string.IsNullOrWhiteSpace(i.IsCommand ? i.Command : i.Path))))
                throw new InvalidDataException("备份中的皮肤、分组或启动项不完整。");
            return new ConfigBackupRestore(bytes, config);
        }
        catch (JsonException ex)
        {
            throw new InvalidDataException("备份格式错误或文件已损坏。", ex);
        }
    }

    private static void RejectDuplicateFields(JsonElement element)
    {
        if (element.ValueKind == JsonValueKind.Object)
        {
            var names = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            foreach (var field in element.EnumerateObject())
            {
                if (!names.Add(field.Name)) throw new InvalidDataException("备份中存在重复字段。");
                RejectDuplicateFields(field.Value);
            }
        }
        else if (element.ValueKind == JsonValueKind.Array)
            foreach (var child in element.EnumerateArray()) RejectDuplicateFields(child);
    }

    public (string RestoredPath, string? SafetyCopy) Restore(SettingsMaintenanceService maintenance)
    {
        var location = maintenance.Resolve();
        var locator = new ConfigLocationService(Directory.GetParent(maintenance.DefaultDirectory)!.FullName);
        var target = Path.Combine(locator.DefaultDirectory, "Restored", Guid.NewGuid().ToString("N"));
        var staged = new ConfigStore(configDirectory: target);
        Directory.CreateDirectory(target);
        using (var output = new FileStream(staged.ConfigPath, FileMode.CreateNew, FileAccess.Write, FileShare.None))
        {
            output.Write(_bytes);
            output.Flush(flushToDisk: true);
        }
        var loaded = staged.Load();
        if (staged.LastLoadWarning != null || loaded.Groups.Count != GroupCount ||
            loaded.Groups.Sum(g => g.Items.Count) != ItemCount ||
            !File.ReadAllBytes(staged.ConfigPath).AsSpan().SequenceEqual(_bytes))
            throw new InvalidDataException("恢复副本未通过启动校验，未切换配置位置。");

        var safetyCopy = File.Exists(location.ConfigPath) ? maintenance.CreateBackup() : null;
        // Commit last. The running ConfigStore stays bound to the old path, even at shutdown.
        locator.SetCustomDirectory(target);
        return (staged.ConfigPath, safetyCopy);
    }
}
