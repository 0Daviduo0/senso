using System.Diagnostics;
using Microsoft.UI.Xaml;

namespace Senso.Services;

public static class AppSettings
{
    public static event Action? ThemeChanged;

    /// <summary>system, light or dark.</summary>
    public static string Theme
    {
        get => Ini.Get(Ini.ReadFile(Paths.App), "theme") ?? "system";
        set
        {
            Ini.SetInFile(Paths.App, "theme", value);
            ThemeChanged?.Invoke();
        }
    }

    /// <summary>Show input reports per second on the device cards. Off by default.</summary>
    public static bool ShowReportRate
    {
        get => Ini.Get(Ini.ReadFile(Paths.App), "report_rate") == "1";
        set => Ini.SetInFile(Paths.App, "report_rate", value ? "1" : null);
    }

    public static ElementTheme ElementTheme => Theme switch
    {
        "light" => ElementTheme.Light,
        "dark" => ElementTheme.Dark,
        _ => ElementTheme.Default,
    };
}

/// <summary>
/// Starts the engine at sign-in with a Task Scheduler task for the current
/// user. Unlike the Run key, a task can wait for the session to settle and
/// is not throttled by the startup apps delay.
/// </summary>
public static class Autostart
{
    private const string TaskName = "Senso";

    private static (int Code, string Output) Schtasks(params string[] args)
    {
        var psi = new ProcessStartInfo("schtasks.exe")
        {
            CreateNoWindow = true,
            UseShellExecute = false,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
        };
        foreach (var a in args)
        {
            psi.ArgumentList.Add(a);
        }
        using var p = Process.Start(psi)!;
        var output = p.StandardOutput.ReadToEnd() + p.StandardError.ReadToEnd();
        p.WaitForExit();
        return (p.ExitCode, output);
    }

    public static bool IsEnabled() => Schtasks("/Query", "/TN", TaskName).Code == 0;

    /// <summary>Returns null on success, or the error.</summary>
    public static string? Enable()
    {
        if (Paths.Engine is not { } exe)
        {
            return "senso-core.exe non trovato";
        }
        var (code, output) = Schtasks(
            "/Create", "/TN", TaskName, "/TR", $"\"{exe}\"",
            "/SC", "ONLOGON", "/RL", "LIMITED", "/DELAY", "0000:05", "/F");
        return code == 0 ? null : output.Trim();
    }

    public static string? Disable()
    {
        var (code, output) = Schtasks("/Delete", "/TN", TaskName, "/F");
        return code == 0 ? null : output.Trim();
    }
}
