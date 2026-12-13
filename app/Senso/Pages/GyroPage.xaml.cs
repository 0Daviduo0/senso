using System.Diagnostics;
using System.Numerics;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Shapes;
using Senso.Services;

namespace Senso.Pages;

/// <summary>
/// Live gyro and accelerometer of one controller, and the measurement of
/// its gyro bias (<c>gyro.bias</c> in the controller's own settings).
/// </summary>
public sealed partial class GyroPage : Page
{
    /// <summary>Full scale of the rate bars, in degrees per second.</summary>
    private const double RateScale = 360;
    /// <summary>Half the width of a rate bar: up to 220, less on a narrow page.</summary>
    private double _barHalf = 220;
    private static readonly TimeSpan CaptureTime = TimeSpan.FromSeconds(3);
    /// <summary>A capture with a faster rotation than this was not still.</summary>
    private const double StillDps = 4;

    private static readonly string[] AxisNames = ["Beccheggio", "Imbardata", "Rollio"];

    private readonly Rectangle[] _bars = new Rectangle[3];
    private readonly TextBlock[] _values = new TextBlock[3];
    private readonly Grid[] _heads = new Grid[3];
    private readonly Canvas[] _tracks = new Canvas[3];
    private readonly double[] _rates = new double[3];
    private string? _serial;
    private string _devices = "";
    private Motion? _last;

    /// <summary>Estimated orientation of the controller, device to world.</summary>
    private Quaternion _attitude = Quaternion.Identity;
    private readonly Stopwatch _motionClock = new();
    /// <summary>How hard gravity pulls the estimate back to the true tilt, in 1/s.</summary>
    private const float TiltGain = 2f;
    /// <summary>How fast the heading drifts back to facing the player, in 1/s.</summary>
    private const float HeadingReturn = 0.4f;

    private List<short[]>? _capture;
    private double _captureMaxDps;
    private readonly Stopwatch _captureClock = new();

    public GyroPage()
    {
        InitializeComponent();
        for (var i = 0; i < 3; i++)
        {
            Rates.Children.Add(RateRow(i));
        }
        Rates.SizeChanged += (_, e) =>
        {
            var half = Math.Floor(Math.Min(220, e.NewSize.Width / 2));
            if (half != _barHalf && half > 0)
            {
                _barHalf = half;
                SizeBars();
            }
        };
        Loaded += (_, _) =>
        {
            EngineClient.StatusChanged += OnStatus;
            EngineClient.MotionChanged += OnMotion;
            ProfileStore.Changed += ShowCalibration;
            ProfileStore.EditingChanged += OnEditing;
            OnStatus(EngineClient.Status);
        };
        Unloaded += (_, _) =>
        {
            EngineClient.StatusChanged -= OnStatus;
            EngineClient.MotionChanged -= OnMotion;
            ProfileStore.Changed -= ShowCalibration;
            ProfileStore.EditingChanged -= OnEditing;
        };
        SizeBars();
    }

    private UIElement RateRow(int i)
    {
        var panel = new StackPanel { Spacing = 4 };
        var head = _heads[i] = new Grid { HorizontalAlignment = HorizontalAlignment.Left };
        head.Children.Add(new TextBlock { Text = AxisNames[i] });
        _values[i] = new TextBlock
        {
            HorizontalAlignment = HorizontalAlignment.Right,
            Foreground = (Brush)Application.Current.Resources["TextFillColorSecondaryBrush"],
        };
        head.Children.Add(_values[i]);
        panel.Children.Add(head);
        var track = _tracks[i] = new Canvas { Height = 8, HorizontalAlignment = HorizontalAlignment.Left };
        track.Children.Add(new Rectangle
        {
            Height = 8,
            RadiusX = 4,
            RadiusY = 4,
            Fill = (Brush)Application.Current.Resources["ControlFillColorDefaultBrush"],
        });
        track.Children.Add(new Rectangle
        {
            Width = 2,
            Height = 12,
            Fill = (Brush)Application.Current.Resources["ControlStrokeColorDefaultBrush"],
        });
        Canvas.SetTop(track.Children[1], -2);
        _bars[i] = new Rectangle
        {
            Height = 8,
            RadiusX = 4,
            RadiusY = 4,
            Fill = (Brush)Application.Current.Resources["AccentFillColorDefaultBrush"],
        };
        track.Children.Add(_bars[i]);
        panel.Children.Add(track);
        return panel;
    }

    /// <summary>The controller is the one chosen in the sidebar.</summary>
    private void OnStatus(EngineStatus? s)
    {
        var editing = ProfileStore.IsController(ProfileStore.Editing) ? ProfileStore.SerialOf(ProfileStore.Editing) : null;
        var serial = s?.Devices.Any(d => d.Serial == editing) == true ? editing : null;
        var devices = string.Join(",", s?.Devices.Select(d => d.Serial + d.Product) ?? []);
        if (devices == _devices && serial == _serial && s is not null)
        {
            return;
        }
        _devices = devices;
        if (serial != _serial)
        {
            _serial = serial;
            _capture = null;
            CalibrationProgress.Visibility = Visibility.Collapsed;
        }
        _last = null;
        LoadModel();
        ShowState(s);
        ShowCalibration();
    }

    private void ShowState(EngineStatus? s)
    {
        var none = s is null ? "Il motore non è in esecuzione."
            : _serial is null ? "Scegli un controller collegato nella barra a lato."
            : _last is null ? "In attesa dei dati del giroscopio…"
            : null;
        NoMotion.Text = none ?? "";
        NoMotion.Visibility = none is null ? Visibility.Collapsed : Visibility.Visible;
        var cards = _serial is null ? Visibility.Collapsed : Visibility.Visible;
        PreviewCard.Visibility = cards;
        CalibrationCard.Visibility = cards;
    }

    private void OnEditing() => OnStatus(EngineClient.Status);

    private void LoadModel()
    {
        var device = EngineClient.Status?.Devices.FirstOrDefault(d => d.Serial == _serial);
        if (device is not null)
        {
            Wireframe.Load(Controls.ControllerArt.WirePath(device.Product));
        }
        OnRecenter(this, new RoutedEventArgs());
    }

    private void OnRecenter(object sender, RoutedEventArgs e)
    {
        _attitude = Quaternion.Identity;
        _motionClock.Reset();
        Wireframe.Orientation = _attitude;
    }

    /// <summary>
    /// Mahony filter: the gyro turns the estimate, gravity corrects its tilt,
    /// and the heading, which nothing measures, eases back to the player.
    /// Sensor frame: x right, y out of the face, z towards the player.
    /// </summary>
    private void Track(Motion m)
    {
        var dt = _motionClock.IsRunning ? (float)Math.Min(_motionClock.Elapsed.TotalSeconds, 0.1) : 0f;
        _motionClock.Restart();
        var rate = new Vector3((float)m.Dps[0], (float)m.Dps[1], (float)m.Dps[2]) * (MathF.PI / 180f);
        var g = new Vector3((float)m.G[0], (float)m.G[1], (float)m.G[2]);
        var length = g.Length();
        if (length is > 0.7f and < 1.3f)
        {
            // Where the estimate puts "up" in the controller's frame. At
            // rest the accelerometer reads +1 g up.
            var up = Vector3.Transform(Vector3.UnitY, Quaternion.Conjugate(_attitude));
            rate += Vector3.Cross(g / length, up) * TiltGain;
        }
        if (dt > 0)
        {
            var angle = rate.Length() * dt;
            if (angle > 1e-6f)
            {
                var step = Quaternion.CreateFromAxisAngle(Vector3.Normalize(rate), angle);
                _attitude = Quaternion.Normalize(_attitude * step);
            }
            // Heading: where the side facing the player points, seen from above.
            var toward = Vector3.Transform(Vector3.UnitZ, _attitude);
            if (toward.X * toward.X + toward.Z * toward.Z > 0.05f)
            {
                var heading = MathF.Atan2(toward.X, toward.Z);
                var back = Quaternion.CreateFromAxisAngle(Vector3.UnitY, -heading * Math.Min(1f, HeadingReturn * dt));
                _attitude = Quaternion.Normalize(back * _attitude);
            }
        }
        Wireframe.Orientation = _attitude;
    }

    private void OnMotion(Motion m)
    {
        if (m.Serial != _serial)
        {
            return;
        }
        var first = _last is null;
        _last = m;
        if (first)
        {
            ShowState(EngineClient.Status);
            ShowCalibration();
        }
        Track(m);
        for (var i = 0; i < 3; i++)
        {
            _rates[i] = m.Dps[i];
            PlaceBar(i);
            _values[i].Text = $"{m.Dps[i]:0} °/s";
        }
        // Flat on a table the accelerometer reads 1 g on y.
        var (x, y, z) = (m.G[0], m.G[1], m.G[2]);
        var side = Math.Atan2(x, y) * 180 / Math.PI;
        var forward = Math.Atan2(z, y) * 180 / Math.PI;
        TiltText.Text = $"Lato {side:0}° · avanti {forward:0}°";

        if (_capture is not null)
        {
            _capture.Add(m.RawGyro);
            _captureMaxDps = Math.Max(_captureMaxDps, m.Dps.Max(Math.Abs));
            var t = _captureClock.Elapsed / CaptureTime;
            CalibrationProgress.Value = Math.Min(t, 1);
            if (t >= 1)
            {
                FinishCapture();
            }
        }
    }

    /// <summary>Fits the rate bars to <see cref="_barHalf"/>.</summary>
    private void SizeBars()
    {
        for (var i = 0; i < 3; i++)
        {
            _heads[i].Width = _barHalf * 2;
            _tracks[i].Width = _barHalf * 2;
            ((Rectangle)_tracks[i].Children[0]).Width = _barHalf * 2;
            Canvas.SetLeft(_tracks[i].Children[1], _barHalf - 1);
            PlaceBar(i);
        }
    }

    private void PlaceBar(int i)
    {
        var v = Math.Clamp(_rates[i] / RateScale, -1, 1) * _barHalf;
        _bars[i].Width = Math.Abs(v);
        Canvas.SetLeft(_bars[i], v < 0 ? _barHalf + v : _barHalf);
    }

    private void ShowCalibration()
    {
        if (_serial is null)
        {
            return;
        }
        var key = ProfileStore.ControllerKey(_serial);
        var own = ProfileStore.Own(key, "gyro.bias");
        CalibrationText.Text = own is null
            ? "In uso: calibrazione di fabbrica" + (_last is { } m ? $" ({string.Join(", ", m.Bias)})." : ".")
            : $"In uso: misurata da Senso ({own}).";
        FactoryButton.IsEnabled = own is not null;
        CalibrateButton.IsEnabled = _capture is null && _last is not null;
    }

    private void OnCalibrate(object sender, RoutedEventArgs e)
    {
        _capture = [];
        _captureMaxDps = 0;
        _captureClock.Restart();
        CalibrationProgress.Value = 0;
        CalibrationProgress.Visibility = Visibility.Visible;
        CalibrationResult.IsOpen = false;
        CalibrateButton.IsEnabled = false;
    }

    private void FinishCapture()
    {
        var samples = _capture!;
        _capture = null;
        CalibrationProgress.Visibility = Visibility.Collapsed;
        if (samples.Count < 30 || _captureMaxDps > StillDps || _serial is null)
        {
            Result(InfoBarSeverity.Warning, "Il controller si è mosso",
                "Appoggialo su un piano, non toccarlo e riprova.");
        }
        else
        {
            var bias = Enumerable.Range(0, 3)
                .Select(i => (int)Math.Round(samples.Average(s => (double)s[i])))
                .ToArray();
            ProfileStore.Set(ProfileStore.ControllerKey(_serial), "gyro.bias", string.Join(", ", bias));
            Result(InfoBarSeverity.Success, "Giroscopio ricalibrato",
                "Il motore usa la nuova misura entro un secondo.");
        }
        ShowCalibration();
    }

    private void OnFactory(object sender, RoutedEventArgs e)
    {
        if (_serial is not null)
        {
            ProfileStore.Set(ProfileStore.ControllerKey(_serial), "gyro.bias", null);
            Result(InfoBarSeverity.Informational, "Calibrazione di fabbrica", "Il motore torna ai valori del controller.");
        }
    }

    private void Result(InfoBarSeverity severity, string title, string message)
    {
        CalibrationResult.Severity = severity;
        CalibrationResult.Title = title;
        CalibrationResult.Message = message;
        CalibrationResult.IsOpen = true;
    }
}
