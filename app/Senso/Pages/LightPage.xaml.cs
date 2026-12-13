using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Senso.Services;
using Windows.UI;

namespace Senso.Pages;

public sealed partial class LightPage : Page
{
    private bool _loading;
    private readonly DispatcherTimer _save = new() { Interval = TimeSpan.FromMilliseconds(250) };

    public LightPage()
    {
        InitializeComponent();
        _save.Tick += (_, _) =>
        {
            _save.Stop();
            SaveColor();
        };
        Loaded += (_, _) =>
        {
            ProfileStore.EditingChanged += Load;
            Load();
        };
        Unloaded += (_, _) =>
        {
            ProfileStore.EditingChanged -= Load;
            if (_save.IsEnabled)
            {
                _save.Stop();
                SaveColor();
            }
        };
    }

    private static string Editing => ProfileStore.Editing;

    private void Load()
    {
        _loading = true;
        // The DualShock 4 has only the light bar, no player lights.
        PlayerCard.Visibility = ProfileStore.EditingHasDualSenseFeatures() ? Visibility.Visible : Visibility.Collapsed;
        var light = ProfileStore.Get(Editing, "light");
        var color = Parse(light);
        ColorSwitch.IsOn = color is not null;
        Picker.Color = color ?? Color.FromArgb(255, 0, 120, 255);
        Picker.IsEnabled = ColorSwitch.IsOn;
        var player = ProfileStore.Get(Editing, "player") ?? "";
        PlayerBox.SelectedItem = PlayerBox.Items.OfType<ComboBoxItem>()
            .FirstOrDefault(i => (string)i.Tag == player) ?? PlayerBox.Items[0];
        _loading = false;
    }

    private static Color? Parse(string? v)
    {
        if (v is null || v.Length != 7 || v[0] != '#'
            || !uint.TryParse(v[1..], System.Globalization.NumberStyles.HexNumber, null, out var n))
        {
            return null;
        }
        return Color.FromArgb(255, (byte)(n >> 16), (byte)(n >> 8), (byte)n);
    }

    /// <summary>A game profile writes <c>none</c> so it does not inherit the default's light.</summary>
    private static void Write(string key, string? value)
    {
        if (value is null && Editing != ProfileStore.Default)
        {
            value = "none";
        }
        ProfileStore.Set(Editing, key, value);
    }

    private void SaveColor()
    {
        var c = Picker.Color;
        Write("light", ColorSwitch.IsOn ? $"#{c.R:X2}{c.G:X2}{c.B:X2}" : null);
    }

    private void OnColorToggled(object sender, RoutedEventArgs e)
    {
        Picker.IsEnabled = ColorSwitch.IsOn;
        if (!_loading)
        {
            SaveColor();
        }
    }

    private void OnColorChanged(ColorPicker sender, ColorChangedEventArgs args)
    {
        if (!_loading && ColorSwitch.IsOn)
        {
            _save.Stop();
            _save.Start();
        }
    }

    private void OnPlayerChanged(object sender, SelectionChangedEventArgs e)
    {
        if (!_loading && PlayerBox.SelectedItem is ComboBoxItem { Tag: string tag })
        {
            Write("player", tag.Length == 0 ? null : tag);
        }
    }
}
