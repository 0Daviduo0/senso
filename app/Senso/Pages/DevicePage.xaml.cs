using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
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
        // A closed InfoBar still takes the panel's spacing.
        EngineBar.Visibility = EngineBar.IsOpen ? Visibility.Visible : Visibility.Collapsed;
        AntiCheatBar.Visibility = AntiCheatBar.IsOpen ? Visibility.Visible : Visibility.Collapsed;
        if (s?.ForcedBy is { } ac)
        {
            AntiCheatBar.Title = $"Anti-cheat rilevato: {ac}";
            AntiCheatBar.Message = "Passthrough finché il gioco resta aperto. Un profilo può ignorarlo, a tuo rischio.";
        }
        if (s is null)
        {
            Devices.Children.Clear();
            _cards.Clear();
        }
        else
        {
            ProfileText.Text = $"Profilo attivo: {s.Profile ?? ProfileStore.Default}";
            ModeText.Text = s.Virtual
                ? "I giochi vedono un controller cablato virtuale dello stesso modello, con zone morte e curve."
                : "I giochi usano il controller vero, senza elaborazione.";
            if (s.VirtualUnavailable is { } why && !s.Virtual)
            {
                ModeText.Text += $" Controller virtuale non disponibile: {why}.";
            }
            // The switch sets the default mode; a game profile may override it.
            VirtualSwitch.IsOn = s.DefaultVirtual;
            VirtualSwitch.Header = s.Profile is null && s.ForcedBy is null ? null : "Modalità predefinita";
            ShowCards(s.Devices);
        }
        NoDevices.Visibility = s is not null && s.Devices.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
        _loading = false;
    }

    /// <summary>The cards shown, by serial, with what each one shows.</summary>
    private readonly List<(string Serial, string Shown, Border Card)> _cards = [];

    /// <summary>
    /// Replaces only the cards whose content changed: the engine reports
    /// every second, and a rebuilt card would close its open tooltips.
    /// </summary>
    private void ShowCards(IReadOnlyList<DeviceStatus> devices)
    {
        var shown = devices.Select(d => (d.Serial, Shown: Describe(d))).ToList();
        if (!shown.Select(x => x.Serial).SequenceEqual(_cards.Select(c => c.Serial)))
        {
            Devices.Children.Clear();
            _cards.Clear();
        }
        for (var i = 0; i < devices.Count; i++)
        {
            if (i < _cards.Count && _cards[i].Shown == shown[i].Shown)
            {
                continue;
            }
            var card = Card(devices[i]);
            if (i < _cards.Count)
            {
                _cards[i] = (shown[i].Serial, shown[i].Shown, card);
                Devices.Children[i] = card;
            }
            else
            {
                _cards.Add((shown[i].Serial, shown[i].Shown, card));
                Devices.Children.Add(card);
            }
        }
    }

    /// <summary>Everything a card shows, to tell when it must change.</summary>
    private static string Describe(DeviceStatus d) =>
        string.Join("|", ProfileStore.CustomName(d.Serial), d.Product, d.Transport, d.Battery, d.Charging,
            AppSettings.ShowReportRate ? d.Rate : 0, d.Virtual, d.Signal);

    private Border Card(DeviceStatus d)
    {
        var name = ProfileStore.CustomName(d.Serial) ?? d.Product;
        var link = d.Transport == "bluetooth" ? "Bluetooth" : "USB";
        var battery = d.Battery switch
        {
            null => "batteria sconosciuta",
            100 when d.Charging => "carica completa",
            { } p when d.Charging => $"{p}% in carica",
            { } p => $"{p}%",
        };
        // Battery and signal have their icons on the right: the line under
        // the name says only what no icon shows.
        var details = (name == d.Product ? "" : d.Product + " · ") + link
            + (AppSettings.ShowReportRate ? $" · {d.Rate} report/s" : "")
            + (d.Virtual ? " · virtuale attivo" : "");
        var grid = new Grid { ColumnSpacing = 16 };
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        Controls.Adaptive.SetWrapBelow(grid, 480);
        grid.Children.Add(new Image
        {
            Source = Controls.ControllerArt.Photo(d.Product),
            Width = 76,
            Height = 60,
            Stretch = Stretch.Uniform,
            VerticalAlignment = VerticalAlignment.Center,
        });
        var text = new StackPanel { Spacing = 2, VerticalAlignment = VerticalAlignment.Center };
        text.Children.Add(new TextBlock
        {
            Text = name,
            Style = (Style)Application.Current.Resources["BodyStrongTextBlockStyle"],
            TextTrimming = TextTrimming.CharacterEllipsis,
        });
        text.Children.Add(new TextBlock
        {
            Text = details,
            TextWrapping = TextWrapping.Wrap,
            Foreground = (Brush)Application.Current.Resources["TextFillColorSecondaryBrush"],
        });
        Grid.SetColumn(text, 1);
        grid.Children.Add(text);

        // Status icons, then the actions: one block that drops under the
        // name on a narrow page.
        var side = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 20, VerticalAlignment = VerticalAlignment.Center };
        if (d.Signal is { } bars)
        {
            var signal = new Controls.SignalIcon(bars) { VerticalAlignment = VerticalAlignment.Center };
            ToolTipService.SetToolTip(signal, Controls.SignalIcon.Describe(bars));
            side.Children.Add(signal);
        }
        var icon = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, VerticalAlignment = VerticalAlignment.Center };
        icon.Children.Add(new TextBlock
        {
            Text = d.Battery is { } level ? $"{level}%" : "?",
            VerticalAlignment = VerticalAlignment.Center,
            Foreground = (Brush)Application.Current.Resources[d.Charging ? "SystemFillColorSuccessBrush" : "TextFillColorSecondaryBrush"],
        });
        icon.Children.Add(new Controls.BatteryIcon(d.Battery, d.Charging));
        ToolTipService.SetToolTip(icon, battery);
        side.Children.Add(icon);

        var actions = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 4, VerticalAlignment = VerticalAlignment.Center };
        var rename = new Button { Content = new FontIcon { Glyph = "\uE8AC", FontSize = 16 } };
        ToolTipService.SetToolTip(rename, "Rinomina");
        AutomationProperties.SetName(rename, "Rinomina");
        rename.Click += async (_, _) => await Rename(d.Serial, d.Product);
        actions.Children.Add(rename);
        var settings = new Button { Content = new FontIcon { Glyph = "\uE713", FontSize = 16 } };
        ToolTipService.SetToolTip(settings, "Impostazioni di questo controller");
        AutomationProperties.SetName(settings, "Impostazioni di questo controller");
        settings.Click += (_, _) => MainWindow.Instance?.EditController(d.Serial);
        actions.Children.Add(settings);
        side.Children.Add(actions);
        Grid.SetColumn(side, 2);
        grid.Children.Add(side);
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

    /// <summary>
    /// Asks for a controller's name. A dialog, not a flyout: a card is
    /// rebuilt when what it shows changes.
    /// </summary>
    private async Task Rename(string serial, string product)
    {
        var box = new TextBox
        {
            Text = ProfileStore.CustomName(serial) ?? "",
            PlaceholderText = product,
            MaxLength = 40,
        };
        box.SelectAll();
        var dialog = new ContentDialog
        {
            XamlRoot = XamlRoot,
            Title = "Nome del controller",
            Content = new StackPanel
            {
                Spacing = 8,
                Children =
                {
                    box,
                    new TextBlock
                    {
                        Text = "Lascialo vuoto per tornare al nome del modello.",
                        Foreground = (Brush)Application.Current.Resources["TextFillColorSecondaryBrush"],
                        Style = (Style)Application.Current.Resources["CaptionTextBlockStyle"],
                    },
                },
            },
            PrimaryButtonText = "Salva",
            CloseButtonText = "Annulla",
            DefaultButton = ContentDialogButton.Primary,
        };
        if (await dialog.ShowAsync() == ContentDialogResult.Primary)
        {
            ProfileStore.SetCustomName(serial, box.Text);
            Show(EngineClient.Status);
        }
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
