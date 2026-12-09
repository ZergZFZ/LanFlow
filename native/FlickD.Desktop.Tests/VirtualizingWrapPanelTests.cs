using System;
using System.Collections.Generic;
using System.Linq;
using System.Text;
using System.Threading;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using FlickD.Desktop.Controls;
using Xunit;

namespace FlickD.Desktop.Tests;

/// <summary>
/// 回归：主界面磁贴区滚轮滚动时「每滚一次少一行」，直到整片内容消失。
/// 面板在虚拟化回收容器后必须保持 Extent / Viewport / 已实现行数稳定，
/// 否则滚动会持续蚕食视口高度。
/// </summary>
public sealed class VirtualizingWrapPanelTests
{
    private const double ItemWidth = 120;
    private const double ItemHeight = 80;
    private const double Spacing = 8;

    [Fact]
    public void WheelScroll_KeepsViewportAndRealizedRowsStable()
    {
        RunOnStaThread(() =>
        {
            var items = Enumerable.Range(0, 120).Select(i => $"item {i}").ToList();
            ListBox list = CreateList(items);
            var window = new Window
            {
                Width = 640,
                Height = 460,
                ShowInTaskbar = false,
                WindowStyle = WindowStyle.None,
                Content = list
            };

            try
            {
                window.Show();
                window.UpdateLayout();

                VirtualizingWrapPanel panel = FindDescendant<VirtualizingWrapPanel>(list)
                    ?? throw new InvalidOperationException("未找到 VirtualizingWrapPanel");
                ScrollViewer viewer = FindDescendant<ScrollViewer>(list)
                    ?? throw new InvalidOperationException("未找到 ScrollViewer");

                var trace = new StringBuilder();
                double initialViewport = panel.ViewportHeight;
                int initialRows = RowsIn(panel);
                int initialRealized = panel.RealizedIndices.Count;
                trace.AppendLine(Describe("初始", panel, viewer));

                for (int step = 1; step <= 6; step++)
                {
                    panel.MouseWheelDown();
                    window.UpdateLayout();
                    trace.AppendLine(Describe($"第{step}次滚动", panel, viewer));
                }

                Assert.True(initialViewport > ItemHeight * 2,
                    $"初始视口只有 {initialViewport:F1}px，不足以复现多行场景\n{trace}");

                // 滚动只应改变偏移，不应改变视口高度与每屏行数。
                Assert.True(Math.Abs(panel.ViewportHeight - initialViewport) < 0.5,
                    $"滚动后视口高度由 {initialViewport:F1} 变为 {panel.ViewportHeight:F1}\n{trace}");
                Assert.True(RowsIn(panel) >= initialRows,
                    $"滚动后可见行数由 {initialRows} 降为 {RowsIn(panel)}\n{trace}");
                Assert.True(panel.RealizedIndices.Count >= initialRealized,
                    $"滚动后已实现条目由 {initialRealized} 降为 {panel.RealizedIndices.Count}\n{trace}");
            }
            finally
            {
                window.Close();
            }
        });
    }

    [Fact]
    public void WheelScroll_LastRowStaysRealizedAtBottom()
    {
        RunOnStaThread(() =>
        {
            var items = Enumerable.Range(0, 120).Select(i => $"item {i}").ToList();
            ListBox list = CreateList(items);
            var window = new Window
            {
                Width = 640,
                Height = 460,
                ShowInTaskbar = false,
                WindowStyle = WindowStyle.None,
                Content = list
            };

            try
            {
                window.Show();
                window.UpdateLayout();

                VirtualizingWrapPanel panel = FindDescendant<VirtualizingWrapPanel>(list)!;
                var trace = new StringBuilder();
                for (int step = 0; step < 30; step++)
                {
                    panel.MouseWheelDown();
                    window.UpdateLayout();
                    trace.AppendLine(Describe($"第{step + 1}次", panel, null));
                }

                // 滚到底后最后一项必须仍被实现，且视口不能被吃掉。
                Assert.Contains(items.Count - 1, panel.RealizedIndices);
                Assert.True(panel.ViewportHeight > ItemHeight,
                    $"滚到底后视口高度塌陷为 {panel.ViewportHeight:F1}px\n{trace}");

                // 再滚回顶部，首项必须重新出现（回收容器要能复用，不能越滚越少）。
                for (int step = 0; step < 40; step++)
                {
                    panel.MouseWheelUp();
                    window.UpdateLayout();
                }

                Assert.Contains(0, panel.RealizedIndices);
                Assert.True(panel.RealizedIndices.Count >= 20,
                    $"滚回顶部后只剩 {panel.RealizedIndices.Count} 个已实现条目\n{trace}");
            }
            finally
            {
                window.Close();
            }
        });
    }

    private static ListBox CreateList(IReadOnlyList<string> items)
    {
        var panelFactory = new FrameworkElementFactory(typeof(VirtualizingWrapPanel));
        panelFactory.SetValue(VirtualizingWrapPanel.ItemWidthProperty, ItemWidth);
        panelFactory.SetValue(VirtualizingWrapPanel.ItemHeightProperty, ItemHeight);
        panelFactory.SetValue(VirtualizingWrapPanel.HorizontalSpacingProperty, Spacing);
        panelFactory.SetValue(VirtualizingWrapPanel.VerticalSpacingProperty, Spacing);
        panelFactory.SetValue(VirtualizingWrapPanel.BufferRowsProperty, 1);

        var textFactory = new FrameworkElementFactory(typeof(TextBlock));
        textFactory.SetBinding(TextBlock.TextProperty, new System.Windows.Data.Binding());

        return ConfigureVirtualization(new ListBox
        {
            Padding = new Thickness(6),
            BorderThickness = new Thickness(0),
            Background = Brushes.Transparent,
            ItemsSource = items,
            ItemsPanel = new ItemsPanelTemplate(panelFactory),
            ItemTemplate = new DataTemplate { VisualTree = textFactory },
            ItemContainerStyle = new Style(typeof(ListBoxItem))
        });
    }

    private static ListBox ConfigureVirtualization(ListBox list)
    {
        ScrollViewer.SetCanContentScroll(list, true);
        ScrollViewer.SetHorizontalScrollBarVisibility(list, ScrollBarVisibility.Hidden);
        ScrollViewer.SetVerticalScrollBarVisibility(list, ScrollBarVisibility.Hidden);
        VirtualizingPanel.SetIsVirtualizing(list, true);
        VirtualizingPanel.SetVirtualizationMode(list, VirtualizationMode.Recycling);
        return list;
    }

    private static int RowsIn(VirtualizingWrapPanel panel)
    {
        double pitch = ItemHeight + Spacing;
        return panel.ViewportHeight <= 0 ? 0 : (int)Math.Floor(panel.ViewportHeight / pitch);
    }

    private static string Describe(string label, VirtualizingWrapPanel panel, ScrollViewer? viewer) =>
        string.Format(
            "{0,-12} extent={1,7:F1} viewport={2,6:F1} offset={3,7:F1} rows={4} realized={5,3} svViewport={6,6:F1}\n             {7}",
            label,
            panel.ExtentHeight,
            panel.ViewportHeight,
            panel.VerticalOffset,
            RowsIn(panel),
            panel.RealizedIndices.Count,
            viewer?.ViewportHeight ?? -1,
            panel.DescribeLayout());

    private static T? FindDescendant<T>(DependencyObject root) where T : DependencyObject
    {
        int count = VisualTreeHelper.GetChildrenCount(root);
        for (int i = 0; i < count; i++)
        {
            DependencyObject child = VisualTreeHelper.GetChild(root, i);
            if (child is T match)
            {
                return match;
            }

            T? nested = FindDescendant<T>(child);
            if (nested is not null)
            {
                return nested;
            }
        }

        return null;
    }

    private static void RunOnStaThread(Action action)
    {
        Exception? failure = null;
        var thread = new Thread(() =>
        {
            try
            {
                action();
            }
            catch (Exception ex)
            {
                failure = ex;
            }
        });
        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();
        thread.Join(TimeSpan.FromSeconds(30));
        Assert.True(thread.Join(0), "STA 测试线程 30 秒内未完成");
        if (failure is not null)
        {
            throw failure;
        }
    }
}
