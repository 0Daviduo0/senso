using Microsoft.UI.Xaml;
using Senso.Services;

namespace Senso;

public partial class App : Application
{
    private Window? _window;

    public App()
    {
        InitializeComponent();
        UnhandledException += (_, e) => Log(e.Exception);
    }

    /// <summary>Appends an error to <c>%LOCALAPPDATA%\Senso\logs\app.log</c>.</summary>
    public static void Log(Exception e)
    {
        try
        {
            var path = Path.Combine(Paths.Data, "logs", "app.log");
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            File.AppendAllText(path, $"{DateTime.Now:yyyy-MM-dd HH:mm:ss.fff} {e}\n");
        }
        catch (IOException)
        {
        }
    }

    protected override void OnLaunched(LaunchActivatedEventArgs args)
    {
        _window = new MainWindow();
        _window.Activate();
    }
}
