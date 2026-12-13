using Windows.Foundation;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace Senso.Controls;

/// <summary>
/// A row of buttons that goes on to a new line when the width runs out,
/// 8 epx apart as Windows spaces adjacent buttons.
/// </summary>
public sealed partial class WrapRow : Panel
{
    private const double Gap = 8;

    protected override Size MeasureOverride(Size available)
    {
        double x = 0, y = 0, line = 0, width = 0;
        foreach (var child in Children)
        {
            child.Measure(new Size(available.Width, double.PositiveInfinity));
            var d = child.DesiredSize;
            if (x > 0 && x + d.Width > available.Width)
            {
                y += line + Gap;
                x = line = 0;
            }
            x += d.Width + Gap;
            line = Math.Max(line, d.Height);
            width = Math.Max(width, x - Gap);
        }
        return new Size(width, y + line);
    }

    protected override Size ArrangeOverride(Size final)
    {
        double x = 0, y = 0, line = 0;
        foreach (var child in Children)
        {
            var d = child.DesiredSize;
            if (x > 0 && x + d.Width > final.Width)
            {
                y += line + Gap;
                x = line = 0;
            }
            child.Arrange(new Rect(x, y, d.Width, d.Height));
            x += d.Width + Gap;
            line = Math.Max(line, d.Height);
        }
        return final;
    }
}
