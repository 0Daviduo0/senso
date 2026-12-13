namespace Senso.Services;

public static class Paths
{
    public static string Data { get; } = Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Senso");

    /// <summary>Engine settings and the default profile.</summary>
    public static string Core => Path.Combine(Data, "core.ini");

    public static string Profiles => Path.Combine(Data, "profiles");

    /// <summary>Settings of single controllers, <c>SERIAL.ini</c>.</summary>
    public static string Controllers => Path.Combine(Data, "controllers");

    /// <summary>The app's own settings (theme).</summary>
    public static string App => Path.Combine(Data, "app.ini");

    public static string Log => Path.Combine(Data, "logs", "core.log");

    /// <summary>
    /// <c>senso-core.exe</c>: next to the app when installed, or in the
    /// repository's <c>target\release</c> during development.
    /// </summary>
    public static string? Engine
    {
        get
        {
            var dir = AppContext.BaseDirectory;
            var local = Path.Combine(dir, "senso-core.exe");
            if (File.Exists(local))
            {
                return local;
            }
            for (var d = new DirectoryInfo(dir); d is not null; d = d.Parent)
            {
                var candidate = Path.Combine(d.FullName, "target", "release", "senso-core.exe");
                if (File.Exists(candidate))
                {
                    return candidate;
                }
            }
            return null;
        }
    }
}
