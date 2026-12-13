using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Markup;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Shapes;

namespace Senso.Controls;

/// <summary>
/// A battery drawn to scale: the fill follows the level, turns red when
/// low, green while charging, and a bolt shows that it is charging.
/// </summary>
public sealed class BatteryIcon : Grid
{
    private const double BodyWidth = 30;
    private const double BodyHeight = 15;
    private const double Inset = 2.5;

    public BatteryIcon(int? level, bool charging)
    {
        Width = BodyWidth + 3;
        Height = BodyHeight;
        VerticalAlignment = VerticalAlignment.Center;
        var stroke = Brush("TextFillColorSecondaryBrush");
        var body = new Border
        {
            Width = BodyWidth,
            Height = BodyHeight,
            HorizontalAlignment = HorizontalAlignment.Left,
            CornerRadius = new CornerRadius(3.5),
            BorderThickness = new Thickness(1.2),
            BorderBrush = stroke,
        };
        Children.Add(body);
        Children.Add(new Border
        {
            Width = 2,
            Height = 6,
            HorizontalAlignment = HorizontalAlignment.Right,
            CornerRadius = new CornerRadius(0, 1, 1, 0),
            Background = stroke,
        });

        var fraction = Math.Clamp((level ?? 0) / 100.0, 0, 1);
        var fill = charging ? Brush("SystemFillColorSuccessBrush")
            : level is <= 20 ? Brush("SystemFillColorCriticalBrush")
            : Brush("TextFillColorPrimaryBrush");
        if (level is not null)
        {
            Children.Add(new Border
            {
                Width = Math.Max(2, (BodyWidth - 2 * Inset) * fraction),
                Height = BodyHeight - 2 * Inset,
                Margin = new Thickness(Inset, 0, 0, 0),
                HorizontalAlignment = HorizontalAlignment.Left,
                CornerRadius = new CornerRadius(1.5),
                Background = fill,
            });
        }
        if (charging)
        {
            // Bolt with an outline in the card colour, so it reads on any fill.
            var bolt = (Geometry)XamlBindingHelper.ConvertValue(
                typeof(Geometry), "M 7,0 L 1.5,8 H 5.5 L 4,14 L 10,5.5 H 6 Z");
            Children.Add(new Microsoft.UI.Xaml.Shapes.Path
            {
                Data = bolt,
                Fill = Brush("TextFillColorPrimaryBrush"),
                Stroke = Brush("SolidBackgroundFillColorBaseBrush"),
                StrokeThickness = 1.2,
                Width = BodyWidth,
                Height = BodyHeight,
                Stretch = Stretch.None,
                HorizontalAlignment = HorizontalAlignment.Left,
                Margin = new Thickness(BodyWidth / 2 - 5.5, 0.5, 0, 0),
            });
        }
    }

    // A missing theme key must not take the whole page down: fall back to the text colour.
    // The indexer, unlike TryGetValue, also searches the merged theme dictionaries.
    private static Brush Brush(string key)
    {
        try
        {
            return (Brush)Application.Current.Resources[key];
        }
        catch (Exception)
        {
            return (Brush)Application.Current.Resources["TextFillColorPrimaryBrush"];
        }
    }
}
