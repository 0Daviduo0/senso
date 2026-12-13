using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Senso.Services;

namespace Senso.Pages;

public sealed partial class DevicePage : Page
{
    private bool _loading;

    public DevicePage()
    {
        InitializeComponent();
        Loaded += (_, _) =>
        {
            EngineClient.StatusChanged += Show;
            Show(EngineClient.Status);
        };
        Unloaded += (_, _) => EngineClient.StatusChanged -= Show;
    }

    private void Show(EngineStatus? s)
    {
        _loading = true;
        EngineBar.IsOpen = s is null;
        ModeCard.Visibility = s is null ? Visibility.Collapsed : Visibility.Visible;
        AntiCheatBar.IsOpen = s?.ForcedBy is not null;
        if (s?.ForcedBy is { } ac)
        {
            AntiCheatBar.Title = $"Anti-cheat rilevato: {ac}";
            AntiCheatBar.Message = "Passthrough finché il gioco resta aperto. Un profilo può ignorarlo, a tuo rischio.";
        }
        Devices.Children.Clear();
        if (s is not null)
        {
            ProfileText.Text = $"Profilo attivo: {s.Profile ?? ProfileStore.Default}";
            ModeText.Text = s.Virtual
                ? "I giochi vedono un DualSense cablato virtuale, con zone morte e curve."
                : "I giochi usano il controller vero, senza elaborazione.";
            if (s.VirtualUnavailable is { } why && !s.Virtual)
            {
                ModeText.Text += $" DualSense virtuale non disponibile: {why}.";
            }
            // The switch sets the default mode; a game profile may override it.
            VirtualSwitch.IsOn = s.DefaultVirtual;
            VirtualSwitch.Header = s.Profile is null && s.ForcedBy is null ? null : "Modalità predefinita";
            foreach (var d in s.Devices)
            {
                Devices.Children.Add(Card(d));
            }
        }
        NoDevices.Visibility = s is not null && s.Devices.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
        _loading = false;
    }

    private static Border Card(DeviceStatus d)
    {
        var name = d.Product.Contains("Edge") ? "DualSense Edge" : "DualSense";
        var link = d.Transport == "bluetooth" ? "Bluetooth" : "USB";
        var battery = d.Battery switch
        {
            null => "batteria sconosciuta",
            100 when d.Charging => "carica completa",
            { } p when d.Charging => $"{p}% in carica",
            { } p => $"{p}%",
        };
        var details = $"{link} · {battery} · {d.Rate} report/s" + (d.Virtual ? " · virtuale attivo" : "");
        var glyph = d.Battery switch
        {
            null => "\uE996",
            _ when d.Charging => "\uE945",
            { } p => ((char)(0xE850 + Math.Clamp(p / 10, 0, 10))).ToString(),
        };
        var grid = new Grid { ColumnSpacing = 16 };
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        grid.Children.Add(new FontIcon { Glyph = "\uE7FC", FontSize = 28 });
        var text = new StackPanel { Spacing = 2 };
        text.Children.Add(new TextBlock { Text = name, Style = (Style)Application.Current.Resources["BodyStrongTextBlockStyle"] });
        text.Children.Add(new TextBlock
        {
            Text = details,
            Foreground = (Brush)Application.Current.Resources["TextFillColorSecondaryBrush"],
        });
        Grid.SetColumn(text, 1);
        grid.Children.Add(text);
        var icon = new FontIcon { Glyph = glyph, FontSize = 20 };
        Grid.SetColumn(icon, 2);
        grid.Children.Add(icon);
        return new Border
        {
            Padding = new Thickness(20, 16, 20, 16),
            CornerRadius = new CornerRadius(8),
            BorderThickness = new Thickness(1),
            Background = (Brush)Application.Current.Resources["CardBackgroundFillColorDefaultBrush"],
            BorderBrush = (Brush)Application.Current.Resources["CardStrokeColorDefaultBrush"],
            Child = grid,
        };
    }

    private void OnVirtualToggled(object sender, RoutedEventArgs e)
    {
        if (!_loading)
        {
            Ini.SetInFile(Paths.Core, "virtual", VirtualSwitch.IsOn ? "1" : "0");
        }
    }

    private void OnStartEngine(object sender, RoutedEventArgs e)
    {
        if (!EngineClient.StartEngine())
        {
            EngineBar.Message = "senso-core.exe non trovato accanto all'app.";
        }
    }
}
