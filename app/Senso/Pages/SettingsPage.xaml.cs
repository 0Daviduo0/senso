using System.Diagnostics;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Senso.Services;

namespace Senso.Pages;

public sealed partial class SettingsPage : Page
{
    private bool _loading = true;

    public SettingsPage()
    {
        InitializeComponent();
        Loaded += async (_, _) =>
        {
            _loading = true;
            var theme = AppSettings.Theme;
            ThemeButtons.SelectedItem = ThemeButtons.Items.OfType<RadioButton>()
                .FirstOrDefault(r => (string)r.Tag == theme) ?? ThemeButtons.Items[0];
            ReportRateSwitch.IsOn = AppSettings.ShowReportRate;
            var app = typeof(App).Assembly.GetName().Version?.ToString(3) ?? "?";
            var engine = EngineClient.Status?.Version is { Length: > 0 } v ? v : "non in esecuzione";
            VersionText.Text = $"Senso {app} · motore {engine}";

            var enabled = await Task.Run(Autostart.IsEnabled);
            AutostartSwitch.IsOn = enabled;
            AutostartSwitch.IsEnabled = Paths.Engine is not null;
            if (Paths.Engine is null)
            {
                AutostartText.Text = "senso-core.exe non trovato accanto all'app.";
            }
            _loading = false;
        };
    }

    private async void OnAutostartToggled(object sender, RoutedEventArgs e)
    {
        if (_loading)
        {
            return;
        }
        var on = AutostartSwitch.IsOn;
        AutostartSwitch.IsEnabled = false;
        var error = await Task.Run(() => on ? Autostart.Enable() : Autostart.Disable());
        AutostartSwitch.IsEnabled = true;
        if (error is not null)
        {
            AutostartText.Text = error;
            _loading = true;
            AutostartSwitch.IsOn = !on;
            _loading = false;
        }
        else
        {
            AutostartText.Text = on
                ? $"Attiva: avvia {Paths.Engine} all'accesso."
                : "Un'attività dell'Utilità di pianificazione avvia il motore in tray all'accesso.";
        }
    }

    private void OnReportRateToggled(object sender, RoutedEventArgs e)
    {
        if (!_loading)
        {
            AppSettings.ShowReportRate = ReportRateSwitch.IsOn;
        }
    }

    private void OnThemeChanged(object sender, SelectionChangedEventArgs e)
    {
        if (!_loading && ThemeButtons.SelectedItem is RadioButton { Tag: string tag })
        {
            AppSettings.Theme = tag;
        }
    }

    private static void Open(string path) =>
        Process.Start(new ProcessStartInfo(path) { UseShellExecute = true });

    private void OnOpenFolder(object sender, RoutedEventArgs e)
    {
        Directory.CreateDirectory(Paths.Data);
        Open(Paths.Data);
    }

    private void OnOpenLog(object sender, RoutedEventArgs e)
    {
        if (File.Exists(Paths.Log))
        {
            Open(Paths.Log);
        }
    }
}
