using FlickD.Desktop.Models;

namespace FlickD.Desktop.Services;

// 已管理项目工作区检索：只以 AppConfig 中用户已收纳的项目为输入，
// 不扫描开始菜单、用户目录或全盘文件，也不依赖 Everything 等外部服务。
// 匹配、排序规则集中在 Core，WPF 只负责输入、展示与动作转发。
public static class WorkspaceSearch
{
    // 只投影现有项目，不向配置插入虚拟分组，也不改变手排顺序。
    public static IReadOnlyList<SearchMatch> Recent(AppConfig config, int limit = 10) =>
        config.Groups.SelectMany(group => group.Items
                .Where(item => item.IsEnabled && item.LastUsedUtc.HasValue)
                .Select(item => new SearchMatch(group, item, 0)))
            .OrderByDescending(match => match.Item.LastUsedUtc)
            .Take(limit)
            .ToList();

    public static string[] SplitAliases(string? aliases) => string.IsNullOrWhiteSpace(aliases)
        ? []
        : aliases.Split(new[] { ',', '，', '、', ';', '；' }, StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);

    // 返回带所属分组的匹配结果；空查询返回空集合。
    public static IReadOnlyList<SearchMatch> Search(AppConfig config, string? query)
    {
        var text = (query ?? string.Empty).Trim();
        if (text.Length == 0)
        {
            return [];
        }

        var queryInitials = IsAsciiQuery(text) ? PinyinInitialService.ToInitials(text) : null;
        var matches = new List<SearchMatch>();
        foreach (var group in config.Groups)
        {
            foreach (var item in group.Items)
            {
                var score = Score(item, text, queryInitials);
                if (score > 0)
                {
                    matches.Add(new SearchMatch(group, item, score));
                }
            }
        }

        // 精确名称 > 精确别名 > 前缀 > 拼音前缀 > 包含 > 拼音包含 > 路径/命令。
        return matches
            .OrderByDescending(match => match.Score)
            .ThenByDescending(match => match.Item.UseCount)
            .ThenByDescending(match => match.Item.LastUsedUtc)
            .ThenBy(match => match.Item.Name, StringComparer.CurrentCultureIgnoreCase)
            .ToList();
    }

    private static int Score(LauncherItem item, string text, string? queryInitials)
    {
        if (item.DisplayName.Equals(text, StringComparison.OrdinalIgnoreCase) ||
            item.Name.Equals(text, StringComparison.OrdinalIgnoreCase))
        {
            return 7;
        }

        var best = ScoreLabel(item.Name, text, queryInitials);
        foreach (var alias in SplitAliases(item.Aliases))
        {
            if (alias.Equals(text, StringComparison.OrdinalIgnoreCase)) return 6;
            best = Math.Max(best, ScoreLabel(alias, text, queryInitials));
        }

        if (best > 0) return best;
        return item.Path.Contains(text, StringComparison.OrdinalIgnoreCase) ||
               item.Command.Contains(text, StringComparison.OrdinalIgnoreCase) ? 1 : 0;
    }

    private static int ScoreLabel(string label, string text, string? queryInitials)
    {
        if (label.StartsWith(text, StringComparison.OrdinalIgnoreCase)) return 5;

        if (!string.IsNullOrEmpty(queryInitials))
        {
            var initials = PinyinInitialService.ToInitials(label);
            if (initials.StartsWith(queryInitials, StringComparison.Ordinal)) return 4;
            if (label.Contains(text, StringComparison.OrdinalIgnoreCase)) return 3;
            return initials.Contains(queryInitials, StringComparison.Ordinal) ? 2 : 0;
        }
        return label.Contains(text, StringComparison.OrdinalIgnoreCase) ? 3 : 0;
    }

    private static bool IsAsciiQuery(string text)
    {
        foreach (var ch in text)
        {
            if (ch > 0x7F)
            {
                return false;
            }
        }

        return true;
    }
}

// Score 仅用于排序，不参与记录相等性；调用方通常只使用 Group 与 Item。
public sealed record SearchMatch(Group Group, LauncherItem Item, int Score);
