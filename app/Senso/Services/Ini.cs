using System.Globalization;
using System.Text;

namespace Senso.Services;

/// <summary>
/// The engine's <c>key = value</c> files, read and edited the way the engine
/// does it (see <c>senso_shape::config</c>): a comment is a <c>#</c> at the
/// start of a line, or a <c>#</c> between spaces; edits keep every other
/// line as it is.
/// </summary>
public static class Ini
{
    public static string StripComment(string line)
    {
        if (line.TrimStart().StartsWith('#'))
        {
            return "";
        }
        for (var i = line.IndexOf('#'); i >= 0; i = line.IndexOf('#', i + 1))
        {
            var before = i > 0 && char.IsWhiteSpace(line[i - 1]);
            var after = i + 1 >= line.Length || char.IsWhiteSpace(line[i + 1]);
            if (before && after)
            {
                return line[..i];
            }
        }
        return line;
    }

    public static (string Key, string Value)? Split(string line)
    {
        line = StripComment(line);
        var eq = line.IndexOf('=');
        if (eq < 0)
        {
            return null;
        }
        return (line[..eq].Trim(), line[(eq + 1)..].Trim());
    }

    /// <summary>Value of the last line with <paramref name="key"/>.</summary>
    public static string? Get(string text, string key)
    {
        string? value = null;
        foreach (var line in text.Split('\n'))
        {
            if (Split(line.TrimEnd('\r')) is { } kv && kv.Key == key)
            {
                value = kv.Value;
            }
        }
        return value;
    }

    /// <summary>
    /// <paramref name="text"/> with <paramref name="key"/> set, or removed
    /// when <paramref name="value"/> is null.
    /// </summary>
    public static string Set(string text, string key, string? value)
    {
        var sb = new StringBuilder();
        var done = false;
        foreach (var raw in text.Split('\n'))
        {
            var line = raw.TrimEnd('\r');
            if (Split(line) is { } kv && kv.Key == key)
            {
                if (value is not null && !done)
                {
                    sb.Append(key).Append('=').Append(value).Append('\n');
                    done = true;
                }
                continue;
            }
            sb.Append(line).Append('\n');
        }
        var result = sb.ToString().TrimEnd('\n');
        result = result.Length == 0 ? "" : result + "\n";
        if (value is not null && !done)
        {
            result += $"{key}={value}\n";
        }
        return result;
    }

    public static string ReadFile(string path)
    {
        try
        {
            return File.ReadAllText(path);
        }
        catch (IOException)
        {
            return "";
        }
        catch (UnauthorizedAccessException)
        {
            return "";
        }
    }

    public static void SetInFile(string path, string key, string? value)
    {
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        File.WriteAllText(path, Set(ReadFile(path), key, value));
    }

    /// <summary>A fraction written as <c>0.1</c> or <c>10%</c>.</summary>
    public static double? Fraction(string? v)
    {
        if (string.IsNullOrWhiteSpace(v))
        {
            return null;
        }
        v = v.Trim();
        var percent = v.EndsWith('%');
        if (percent)
        {
            v = v[..^1].Trim();
        }
        if (!double.TryParse(v, NumberStyles.Float, CultureInfo.InvariantCulture, out var n))
        {
            return null;
        }
        return percent ? n / 100 : n;
    }

    public static string Percent(double v) =>
        (Math.Round(v * 1000) / 10).ToString(CultureInfo.InvariantCulture) + "%";

    public static string Number(double v) =>
        Math.Round(v, 2).ToString(CultureInfo.InvariantCulture);
}
