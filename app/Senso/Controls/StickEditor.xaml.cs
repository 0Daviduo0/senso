using System.Globalization;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Input;
using Senso.Services;

namespace Senso.Controls;

/// <summary>
/// Deadzone, curve and inversion of one stick, with a live preview of the
/// raw position and the one the game receives.
/// </summary>
public sealed partial class StickEditor : UserControl
{
    private const double Size = 220;
    private const double R = Size / 2;

    /// <summary><c>left</c> or <c>right</c>.</summary>
    public string Side { get; set; } = "left";

    public string Title
    {
        get => TitleText.Text;
        set => TitleText.Text = value;
    }

    // True until the first Load: XAML raises ValueChanged while it sets Minimum.
    private bool _loading = true;

    public StickEditor()
    {
        InitializeComponent();
        Loaded += (_, _) =>
        {
            ProfileStore.EditingChanged += Load;
            ProfileStore.EditingChanged += OnEditingChanged;
            ProfileStore.Changed += Load;
            EngineClient.Live += OnLive;
            EngineClient.StatusChanged += OnStatus;
            Load();
            OnStatus(EngineClient.Status);
        };
        Unloaded += (_, _) =>
        {
            ProfileStore.EditingChanged -= Load;
            ProfileStore.EditingChanged -= OnEditingChanged;
            ProfileStore.Changed -= Load;
            EngineClient.Live -= OnLive;
            EngineClient.StatusChanged -= OnStatus;
        };
        Place(RawDot, 0, 0);
        Place(ShapedDot, 0, 0);
    }

    private string Key(string name) => $"{Side}.{name}";

    private string? Value(string name) => ProfileStore.Get(ProfileStore.Editing, Key(name));

    /// <summary>
    /// Writes a key; null means "no change to the input". The default
    /// profile drops the key, a game profile writes the neutral value so
    /// it does not inherit the default's.
    /// </summary>
    private void Write(string name, string? value)
    {
        if (_loading)
        {
            return;
        }
        if (value is null && ProfileStore.Editing != ProfileStore.Default)
        {
            value = name switch
            {
                "deadzone" => "off",
                "curve" => "linear",
                "invert" => "none",
                _ => "0%",
            };
        }
        ProfileStore.Set(ProfileStore.Editing, Key(name), value);
    }

    private static void Select(ComboBox box, string tag)
    {
        box.SelectedItem = box.Items.OfType<ComboBoxItem>().FirstOrDefault(i => (string)i.Tag == tag)
            ?? box.Items[0];
    }

    private static string TagOf(ComboBox box) => (box.SelectedItem as ComboBoxItem)?.Tag as string ?? "";

    private void Load()
    {
        _loading = true;
        Select(DeadzoneBox, Value("deadzone") ?? "off");
        InnerSlider.Value = (Ini.Fraction(Value("inner")) ?? 0) * 100;
        OuterSlider.Value = (Ini.Fraction(Value("outer")) ?? 0) * 100;
        AntiSlider.Value = (Ini.Fraction(Value("anti")) ?? 0) * 100;
        var curve = (Value("curve") ?? "linear").Split(' ', 2, StringSplitOptions.TrimEntries);
        Select(CurveBox, curve[0]);
        if (curve[0] == "exp" && curve.Length > 1
            && double.TryParse(curve[1], NumberStyles.Float, CultureInfo.InvariantCulture, out var e))
        {
            ExpSlider.Value = e;
        }
        else
        {
            ExpSlider.Value = 1.5;
        }
        PointsBox.Text = curve[0] == "points" && curve.Length > 1 ? Curves.ToPercent(curve[1]) : "";
        var invert = Value("invert") ?? "none";
        InvertX.IsOn = invert.Contains('x');
        InvertY.IsOn = invert.Contains('y');
        InheritButton.Visibility = ProfileStore.Editing == ProfileStore.Default
            ? Visibility.Collapsed
            : Visibility.Visible;
        UpdateVisibility();
        UpdateRings();
        _loading = false;
    }

    private void UpdateVisibility()
    {
        var dz = TagOf(DeadzoneBox) != "off";
        InnerSlider.IsEnabled = dz;
        var curve = TagOf(CurveBox);
        ExpSlider.Visibility = curve == "exp" ? Visibility.Visible : Visibility.Collapsed;
        PointsBox.Visibility = curve == "points" ? Visibility.Visible : Visibility.Collapsed;
        if (curve != "points")
        {
            PointsError.Visibility = Visibility.Collapsed;
        }
    }

    private void UpdateRings()
    {
        var inner = TagOf(DeadzoneBox) == "off" ? 0 : InnerSlider.Value / 100 * R;
        InnerDisc.Width = InnerDisc.Height = inner * 2;
        Canvas.SetLeft(InnerDisc, R - inner);
        Canvas.SetTop(InnerDisc, R - inner);
        var outer = (1 - OuterSlider.Value / 100) * R;
        OuterRing.Width = OuterRing.Height = outer * 2;
        Canvas.SetLeft(OuterRing, R - outer);
        Canvas.SetTop(OuterRing, R - outer);
        OuterRing.Visibility = OuterSlider.Value > 0 ? Visibility.Visible : Visibility.Collapsed;
    }

    private void OnDeadzoneChanged(object sender, SelectionChangedEventArgs e)
    {
        var tag = TagOf(DeadzoneBox);
        Write("deadzone", tag == "off" ? null : tag);
        if (!_loading && tag != "off" && InnerSlider.Value == 0)
        {
            InnerSlider.Value = 8;
        }
        UpdateVisibility();
        UpdateRings();
    }

    private void OnSliderChanged(object sender, RangeBaseValueChangedEventArgs e)
    {
        if (_loading)
        {
            return;
        }
        if (ReferenceEquals(sender, InnerSlider))
        {
            Write("inner", InnerSlider.Value == 0 ? null : $"{InnerSlider.Value:0}%");
        }
        else if (ReferenceEquals(sender, OuterSlider))
        {
            Write("outer", OuterSlider.Value == 0 ? null : $"{OuterSlider.Value:0}%");
        }
        else if (ReferenceEquals(sender, AntiSlider))
        {
            Write("anti", AntiSlider.Value == 0 ? null : $"{AntiSlider.Value:0}%");
        }
        else if (ReferenceEquals(sender, ExpSlider))
        {
            Write("curve", "exp " + Ini.Number(ExpSlider.Value));
        }
        UpdateRings();
    }

    private void OnCurveChanged(object sender, SelectionChangedEventArgs e)
    {
        UpdateVisibility();
        if (_loading)
        {
            return;
        }
        switch (TagOf(CurveBox))
        {
            case "linear":
                Write("curve", null);
                break;
            case "exp":
                Write("curve", "exp " + Ini.Number(ExpSlider.Value));
                break;
            case "points":
                if (PointsBox.Text.Length == 0)
                {
                    PointsBox.Text = "25:10 50:35 75:65";
                }
                ApplyPoints();
                break;
        }
    }

    private void ApplyPoints()
    {
        var (value, error) = Curves.ParsePoints(PointsBox.Text);
        PointsError.Text = error ?? "";
        PointsError.Visibility = error is null ? Visibility.Collapsed : Visibility.Visible;
        if (value is not null)
        {
            Write("curve", value);
        }
    }

    private void OnPointsLostFocus(object sender, RoutedEventArgs e)
    {
        if (TagOf(CurveBox) == "points")
        {
            ApplyPoints();
        }
    }

    private void OnPointsKeyDown(object sender, KeyRoutedEventArgs e)
    {
        if (e.Key == Windows.System.VirtualKey.Enter)
        {
            ApplyPoints();
        }
    }

    private void OnInvertToggled(object sender, RoutedEventArgs e)
    {
        var v = (InvertX.IsOn ? "x" : "") + (InvertY.IsOn ? "y" : "");
        Write("invert", v.Length == 0 ? null : v);
    }

    private void OnInherit(object sender, RoutedEventArgs e)
    {
        ProfileStore.Inherit(ProfileStore.Editing, Side + ".");
    }

    private void OnEditingChanged() => OnStatus(EngineClient.Status);

    private void OnStatus(EngineStatus? s)
    {
        var active = s?.Profile ?? ProfileStore.Default;
        PreviewHint.Text = s is null
            ? "Il motore non è in esecuzione: niente anteprima."
            : s.Devices.Count == 0
                ? "Nessun controller collegato."
                : !ProfileStore.PreviewMatchesEditing(s)
                    ? $"Il punto colorato segue il profilo attivo ({active})."
                    : "";
    }

    private void OnLive(string serial, byte[] raw, byte[] shaped)
    {
        if (ProfileStore.PreviewSerial(EngineClient.Status) is { } shown && shown != serial)
        {
            return;
        }
        var i = Side == "left" ? 0 : 2;
        Place(RawDot, Unit(raw[i]), Unit(raw[i + 1]));
        Place(ShapedDot, Unit(shaped[i]), Unit(shaped[i + 1]));
        RawText.Text = $"Grezzo {raw[i]},{raw[i + 1]}";
        ShapedText.Text = $"Al gioco {shaped[i]},{shaped[i + 1]}";
    }

    private static double Unit(byte v) => (v - 127.5) / 127.5;

    private static void Place(FrameworkElement dot, double x, double y)
    {
        Canvas.SetLeft(dot, R + x * R - dot.Width / 2);
        Canvas.SetTop(dot, R + y * R - dot.Height / 2);
    }
}
