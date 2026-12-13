using System.Globalization;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Input;
using Senso.Services;

namespace Senso.Controls;

/// <summary>Travel range and curve of one trigger, with live bars.</summary>
public sealed partial class TriggerEditor : UserControl
{
    /// <summary><c>l2</c> or <c>r2</c>.</summary>
    public string Side { get; set; } = "l2";

    public string Title
    {
        get => TitleText.Text;
        set => TitleText.Text = value;
    }

    // True until the first Load: XAML raises ValueChanged while it sets Minimum.
    private bool _loading = true;

    public TriggerEditor()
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
    }

    private string Key(string name) => $"{Side}.{name}";

    private string? Value(string name) => ProfileStore.Get(ProfileStore.Editing, Key(name));

    /// <summary>Null means "no change"; see <see cref="StickEditor"/>.</summary>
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
                "end" => "100%",
                "curve" => "linear",
                _ => "0%",
            };
        }
        ProfileStore.Set(ProfileStore.Editing, Key(name), value);
    }

    private static string TagOf(ComboBox box) => (box.SelectedItem as ComboBoxItem)?.Tag as string ?? "";

    private void Load()
    {
        // Only the DualSense has adaptive triggers.
        AdaptiveNote.Visibility = ProfileStore.EditingHasDualSenseFeatures() ? Visibility.Visible : Visibility.Collapsed;
        _loading = true;
        StartSlider.Value = (Ini.Fraction(Value("start")) ?? 0) * 100;
        EndSlider.Value = (Ini.Fraction(Value("end")) ?? 1) * 100;
        var curve = (Value("curve") ?? "linear").Split(' ', 2, StringSplitOptions.TrimEntries);
        CurveBox.SelectedItem = CurveBox.Items.OfType<ComboBoxItem>().FirstOrDefault(i => (string)i.Tag == curve[0])
            ?? CurveBox.Items[0];
        ExpSlider.Value = curve[0] == "exp" && curve.Length > 1
            && double.TryParse(curve[1], NumberStyles.Float, CultureInfo.InvariantCulture, out var e)
            ? e
            : 1.5;
        PointsBox.Text = curve[0] == "points" && curve.Length > 1 ? Curves.ToPercent(curve[1]) : "";
        InheritButton.Visibility = ProfileStore.Editing == ProfileStore.Default
            ? Visibility.Collapsed
            : Visibility.Visible;
        UpdateVisibility();
        _loading = false;
    }

    private void UpdateVisibility()
    {
        var curve = TagOf(CurveBox);
        ExpSlider.Visibility = curve == "exp" ? Visibility.Visible : Visibility.Collapsed;
        PointsBox.Visibility = curve == "points" ? Visibility.Visible : Visibility.Collapsed;
        if (curve != "points")
        {
            PointsError.Visibility = Visibility.Collapsed;
        }
    }

    private void OnSliderChanged(object sender, RangeBaseValueChangedEventArgs e)
    {
        if (_loading)
        {
            return;
        }
        if (ReferenceEquals(sender, StartSlider) || ReferenceEquals(sender, EndSlider))
        {
            // The engine wants the end at least 5% past the start.
            if (EndSlider.Value < StartSlider.Value + 5)
            {
                if (ReferenceEquals(sender, StartSlider))
                {
                    EndSlider.Value = Math.Min(100, StartSlider.Value + 5);
                }
                else
                {
                    StartSlider.Value = Math.Max(0, EndSlider.Value - 5);
                }
            }
            Write("start", StartSlider.Value == 0 ? null : $"{StartSlider.Value:0}%");
            Write("end", EndSlider.Value >= 100 ? null : $"{EndSlider.Value:0}%");
        }
        else if (ReferenceEquals(sender, ExpSlider))
        {
            Write("curve", "exp " + Ini.Number(ExpSlider.Value));
        }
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
                    ? $"«Al gioco» segue il profilo attivo ({active})."
                    : "";
    }

    private void OnLive(string serial, byte[] raw, byte[] shaped)
    {
        if (ProfileStore.PreviewSerial(EngineClient.Status) is { } shown && shown != serial)
        {
            return;
        }
        var i = Side == "l2" ? 4 : 5;
        RawBar.Value = raw[i];
        ShapedBar.Value = shaped[i];
        RawText.Text = $"Grezzo {raw[i]}";
        ShapedText.Text = $"Al gioco {shaped[i]}";
    }
}
