using System.IO;

namespace FlickD.Desktop.Services;

/// <summary>
/// 启动项路径与显示名的纯规则。
/// 资源管理器从导航树/面包屑拖出的文件夹路径常带尾部目录分隔符（如 C:\Users\X\Pictures\），
/// Path.GetFileNameWithoutExtension 对这类路径返回空串，必须先去尾再取名，否则条目会没有名字。
/// </summary>
public static class ItemNaming
{
    /// <summary>入库前归一化路径：去掉尾部目录分隔符，盘符根（C:\）保持原样。</summary>
    public static string NormalizePath(string path)
    {
        if (string.IsNullOrWhiteSpace(path)) return string.Empty;

        var trimmed = Path.TrimEndingDirectorySeparator(path.Trim());
        // UNC 共享根（\\server\share\）也按根处理，但尾部反斜杠不影响定位，去掉便于去重比较。
        if (trimmed.Length > 3 && (trimmed[^1] == Path.DirectorySeparatorChar || trimmed[^1] == Path.AltDirectorySeparatorChar))
        {
            trimmed = trimmed.TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar);
        }

        return trimmed;
    }

    /// <summary>
    /// 从路径派生显示名。目录保留点号（v1.2 不会变成 v1），文件仍去掉扩展名；
    /// 盘符根（D:\）回退为 D:，无法解析时回退原路径，保证结果非空。
    /// </summary>
    public static string FromPath(string path, bool isDirectory)
    {
        if (string.IsNullOrWhiteSpace(path)) return string.Empty;

        var normalized = NormalizePath(path);
        var name = isDirectory
            ? Path.GetFileName(normalized)
            : Path.GetFileNameWithoutExtension(normalized);
        if (!string.IsNullOrWhiteSpace(name)) return name;

        // 路径本身就是根（D:\、\\server\share\）时没有文件名部分，取最后一个非空路径段。
        var segments = normalized.Split(
            [Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar],
            StringSplitOptions.RemoveEmptyEntries);
        return segments.Length > 0 ? segments[^1] : path;
    }
}
