using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace Senso.Controls;

/// <summary>
/// Responsive layout from the width an element actually gets, not the
/// window's: the sidebar takes a share of the window that changes with its
/// display mode. Breakpoints follow the Windows ones (640 and 1008 epx) and
/// every size is a multiple of 4.
/// </summary>
public static class Adaptive
{
    /// <summary>Window widths at which Windows changes layout, in epx.</summary>
    public const double Small = 640;
    public const double Large = 1008;

    // Page="True" on a page's content panel: its padding follows the width.

    public static readonly DependencyProperty PageProperty = DependencyProperty.RegisterAttached(
        "Page", typeof(bool), typeof(Adaptive), new PropertyMetadata(false, OnPage));

    public static bool GetPage(DependencyObject o) => (bool)o.GetValue(PageProperty);

    public static void SetPage(DependencyObject o, bool v) => o.SetValue(PageProperty, v);

    private static void OnPage(DependencyObject o, DependencyPropertyChangedEventArgs e)
    {
        if (o is FrameworkElement el && e.NewValue is true)
        {
            el.SizeChanged += (_, args) => SetPadding(el, args.NewSize.Width);
        }
    }

    private static void SetPadding(FrameworkElement el, double width)
    {
        // 16 on a phone-sized pane, 24 like NavigationView's own margin,
        // 36 when there is room.
        var side = width < Small ? 16 : width < Large ? 24 : 36;
        var padding = new Thickness(side, width < Small ? 12 : 24, side, 36);
        switch (el)
        {
            case StackPanel p when p.Padding != padding:
                p.Padding = padding;
                break;
            case Grid g when g.Padding != padding:
                g.Padding = padding;
                break;
        }
    }

    // WrapBelow="600" on a Grid: below that width the elements of its last
    // column move to a row of their own under their row, so a side preview
    // or a switch drops under the text instead of squeezing it.

    public static readonly DependencyProperty WrapBelowProperty = DependencyProperty.RegisterAttached(
        "WrapBelow", typeof(double), typeof(Adaptive), new PropertyMetadata(0.0, OnWrapBelow));

    public static double GetWrapBelow(DependencyObject o) => (double)o.GetValue(WrapBelowProperty);

    public static void SetWrapBelow(DependencyObject o, double v) => o.SetValue(WrapBelowProperty, v);

    private static void OnWrapBelow(DependencyObject o, DependencyPropertyChangedEventArgs e)
    {
        if (o is Grid g && e.OldValue is 0.0)
        {
            g.SizeChanged += (_, args) => Wrap(g, args.NewSize.Width < GetWrapBelow(g));
        }
    }

    /// <summary>A grid's layout before wrapping, to undo it.</summary>
    private sealed record Layout(
        List<(GridLength Height, double Min, double Max)> Rows,
        GridLength LastWidth,
        double LastMax,
        GridLength TargetWidth,
        double TargetMax,
        double ColumnSpacing,
        double RowSpacing,
        List<(UIElement E, int Row, int Col, int RowSpan, int ColSpan)> Cells);

    private static readonly System.Runtime.CompilerServices.ConditionalWeakTable<Grid, Layout> Saved = new();

    /// <summary>Applies or undoes the wrap of <paramref name="g"/>.</summary>
    public static void Wrap(Grid g, bool narrow)
    {
        var wrapped = Saved.TryGetValue(g, out var saved);
        if (narrow == wrapped || g.ColumnDefinitions.Count < 2)
        {
            return;
        }
        if (!narrow)
        {
            Restore(g, saved!);
            Saved.Remove(g);
            return;
        }

        var last = g.ColumnDefinitions.Count - 1;
        // Two columns: what moved spans the grid. More: it lines up under
        // the text, past a leading icon or picture.
        var target = last == 1 ? 0 : 1;
        var layout = new Layout(
            g.RowDefinitions.Select(r => (r.Height, r.MinHeight, r.MaxHeight)).ToList(),
            g.ColumnDefinitions[last].Width,
            g.ColumnDefinitions[last].MaxWidth,
            g.ColumnDefinitions[target].Width,
            g.ColumnDefinitions[target].MaxWidth,
            g.ColumnSpacing,
            g.RowSpacing,
            g.Children.Select(c => (c, Grid.GetRow((FrameworkElement)c), Grid.GetColumn((FrameworkElement)c),
                Grid.GetRowSpan((FrameworkElement)c), Grid.GetColumnSpan((FrameworkElement)c))).ToList());
        Saved.Add(g, layout);

        // Each row r becomes 2r (what stays) and 2r+1 (what moved). What
        // stays sizes to content; what moved keeps the row's height, so a
        // star-sized list or editor still fills the page.
        var rows = Math.Max(1, layout.Rows.Count);
        g.RowDefinitions.Clear();
        for (var r = 0; r < rows; r++)
        {
            var height = r < layout.Rows.Count ? layout.Rows[r].Height : new GridLength(1, GridUnitType.Star);
            g.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
            g.RowDefinitions.Add(new RowDefinition { Height = height });
        }
        foreach (var (el, row, col, rowSpan, colSpan) in layout.Cells)
        {
            var fe = (FrameworkElement)el;
            if (col == last)
            {
                Grid.SetRow(fe, row * 2 + 1);
                Grid.SetColumn(fe, target);
                Grid.SetColumnSpan(fe, last + 1 - target);
            }
            else
            {
                Grid.SetRow(fe, row * 2);
                Grid.SetColumnSpan(fe, Math.Min(colSpan, last - col));
            }
            // Up to the last row it covered, without taking the moved row
            // under its own last one.
            Grid.SetRowSpan(fe, rowSpan * 2 - 1);
        }
        g.ColumnDefinitions[last].Width = new GridLength(0);
        g.ColumnDefinitions[last].MaxWidth = double.PositiveInfinity;
        // The column that takes everything fills the width.
        g.ColumnDefinitions[target].Width = new GridLength(1, GridUnitType.Star);
        g.ColumnDefinitions[target].MaxWidth = double.PositiveInfinity;
        if (last == 1)
        {
            g.ColumnSpacing = 0;
        }
        g.RowSpacing = Math.Max(layout.RowSpacing, 16);
    }

    private static void Restore(Grid g, Layout s)
    {
        g.RowDefinitions.Clear();
        foreach (var (height, min, max) in s.Rows)
        {
            g.RowDefinitions.Add(new RowDefinition { Height = height, MinHeight = min, MaxHeight = max });
        }
        var last = g.ColumnDefinitions.Count - 1;
        var target = last == 1 ? 0 : 1;
        g.ColumnDefinitions[target].Width = s.TargetWidth;
        g.ColumnDefinitions[target].MaxWidth = s.TargetMax;
        g.ColumnDefinitions[last].Width = s.LastWidth;
        g.ColumnDefinitions[last].MaxWidth = s.LastMax;
        g.ColumnSpacing = s.ColumnSpacing;
        g.RowSpacing = s.RowSpacing;
        foreach (var (el, row, col, rowSpan, colSpan) in s.Cells)
        {
            var fe = (FrameworkElement)el;
            Grid.SetRow(fe, row);
            Grid.SetColumn(fe, col);
            Grid.SetRowSpan(fe, rowSpan);
            Grid.SetColumnSpan(fe, colSpan);
        }
    }
}
