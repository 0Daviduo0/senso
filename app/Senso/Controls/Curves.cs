using System.Globalization;
using Senso.Services;

namespace Senso.Controls;

/// <summary>Point curves as typed in the editors: <c>25:10 50:35</c>, in percent.</summary>
public static class Curves
{
    /// <summary>The engine's <c>points</c> value, or the error to show.</summary>
    public static (string? Value, string? Error) ParsePoints(string text)
    {
        var outList = new List<string>();
        var lastX = 0.0;
        foreach (var p in text.Split(' ', StringSplitOptions.RemoveEmptyEntries))
        {
            var xy = p.Split(':');
            if (xy.Length != 2
                || !double.TryParse(xy[0].TrimEnd('%'), NumberStyles.Float, CultureInfo.InvariantCulture, out var x)
                || !double.TryParse(xy[1].TrimEnd('%'), NumberStyles.Float, CultureInfo.InvariantCulture, out var y))
            {
                return (null, $"«{p}» non è nella forma x:y");
            }
            if (x <= lastX || x >= 100 || y < 0 || y > 100)
            {
                return (null, "x deve crescere e stare tra 0 e 100 esclusi; y tra 0 e 100");
            }
            lastX = x;
            outList.Add($"{Ini.Number(x)}%:{Ini.Number(y)}%");
        }
        if (outList.Count is 0 or > 16)
        {
            return (null, "Servono da 1 a 16 punti");
        }
        return ("points " + string.Join(' ', outList), null);
    }

    /// <summary>The engine's <c>0.25:0.1</c> pairs as <c>25:10</c>.</summary>
    public static string ToPercent(string points) => string.Join(' ', points
        .Split(' ', StringSplitOptions.RemoveEmptyEntries)
        .Select(p => p.Split(':'))
        .Where(p => p.Length == 2)
        .Select(p => $"{Pct(p[0])}:{Pct(p[1])}"));

    private static string Pct(string v) =>
        Ini.Fraction(v) is { } f ? (Math.Round(f * 1000) / 10).ToString(CultureInfo.InvariantCulture) : v;
}
