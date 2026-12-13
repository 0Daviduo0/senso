using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;

namespace Senso.Controls;

/// <summary>
/// Bluetooth signal in four bars, as Windows 11 draws them: the full set
/// faint, the bars reached on top, red at one bar.
/// </summary>
public sealed class SignalIcon : Grid
{
    // Segoe Fluent Icons: ZeroBars ... FourBars.
    private static readonly string[] Glyphs = ["", "", "", "", ""];

    public SignalIcon(int bars)
    {
        bars = Math.Clamp(bars, 0, 4);
        VerticalAlignment = VerticalAlignment.Center;
        Children.Add(new FontIcon
        {
            Glyph = Glyphs[4],
            FontSize = 16,
            Foreground = Brush("TextFillColorDisabledBrush"),
        });
        Children.Add(new FontIcon
        {
            Glyph = Glyphs[bars],
            FontSize = 16,
            Foreground = Brush(bars <= 1 ? "SystemFillColorCriticalBrush" : "TextFillColorPrimaryBrush"),
        });
    }

    /// <summary>How the bars read, for tooltips.</summary>
    public static string Describe(int bars) => bars switch
    {
        >= 4 => "Segnale ottimo",
        3 => "Segnale buono",
        2 => "Segnale discreto: qualche comando perso",
        _ => "Segnale debole: molti comandi persi",
    };

    private static Brush Brush(string key) => (Brush)Application.Current.Resources[key];
}
