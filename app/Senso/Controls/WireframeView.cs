using System.Numerics;
using System.Runtime.InteropServices.WindowsRuntime;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using Windows.UI;

namespace Senso.Controls;

/// <summary>
/// A controller drawn as lines, turned by an orientation. The lines are the
/// model's sharp and outer edges, baked into a .wire file (see
/// Assets\Controllers\CREDITS.md): "SWF1", vertex and edge counts as u32,
/// float32 x, y, z per vertex in the sensors' frame (x right, y out of the
/// face, z towards the player, half width 1), then u16 pairs.
/// Software drawn into a bitmap: a few thousand short lines a frame.
/// </summary>
public sealed class WireframeView : Grid
{
    /// <summary>The camera looks down at the controller from the player's side.</summary>
    private static readonly Quaternion View = Quaternion.CreateFromAxisAngle(Vector3.UnitX, 60f * MathF.PI / 180f);
    private const float Eye = 5f;

    private readonly Image _image = new() { Stretch = Stretch.None };
    private Vector3[] _vertices = [];
    private (ushort A, ushort B)[] _edges = [];
    private string? _loaded;
    private WriteableBitmap? _bitmap;
    private float[] _ink = [];
    private byte[] _pixels = [];
    private Vector2[] _projected = [];
    private float[] _depth = [];
    private Quaternion _orientation = Quaternion.Identity;

    public WireframeView()
    {
        Children.Add(_image);
        SizeChanged += (_, _) => Resize();
        ActualThemeChanged += (_, _) => Render();
        Loaded += (_, _) => Resize();
    }

    /// <summary>Loads the model in <paramref name="path"/>, once.</summary>
    public void Load(string path)
    {
        if (_loaded == path)
        {
            return;
        }
        _loaded = path;
        try
        {
            using var r = new BinaryReader(File.OpenRead(path));
            if (new string(r.ReadChars(4)) != "SWF1")
            {
                throw new InvalidDataException("not a wire file");
            }
            var nv = r.ReadInt32();
            var ne = r.ReadInt32();
            _vertices = new Vector3[nv];
            for (var i = 0; i < nv; i++)
            {
                _vertices[i] = new Vector3(r.ReadSingle(), r.ReadSingle(), r.ReadSingle());
            }
            _edges = new (ushort, ushort)[ne];
            for (var i = 0; i < ne; i++)
            {
                _edges[i] = (r.ReadUInt16(), r.ReadUInt16());
            }
        }
        catch (Exception e) when (e is IOException or InvalidDataException or UnauthorizedAccessException)
        {
            App.Log(e);
            _vertices = [];
            _edges = [];
        }
        _projected = new Vector2[_vertices.Length];
        _depth = new float[_vertices.Length];
        Render();
    }

    /// <summary>Turns the controller: device frame to world frame.</summary>
    public Quaternion Orientation
    {
        get => _orientation;
        set
        {
            _orientation = value;
            Render();
        }
    }

    private void Resize()
    {
        var scale = XamlRoot?.RasterizationScale ?? 1;
        var w = (int)Math.Round(ActualWidth * scale);
        var h = (int)Math.Round(ActualHeight * scale);
        if (w <= 0 || h <= 0 || (_bitmap?.PixelWidth == w && _bitmap.PixelHeight == h))
        {
            return;
        }
        _bitmap = new WriteableBitmap(w, h);
        _ink = new float[w * h];
        _pixels = new byte[w * h * 4];
        _image.Source = _bitmap;
        _image.Width = ActualWidth;
        _image.Height = ActualHeight;
        Render();
    }

    private void Render()
    {
        if (_bitmap is null)
        {
            return;
        }
        int w = _bitmap.PixelWidth, h = _bitmap.PixelHeight;
        Array.Clear(_ink);

        // The model spans about 2 x 1.6 units: fit it with a margin.
        var size = Math.Min(w / 2.5f, h / 2.1f);
        var center = new Vector2(w / 2f, h / 2f);
        var turn = Quaternion.Concatenate(_orientation, View);
        for (var i = 0; i < _vertices.Length; i++)
        {
            var v = Vector3.Transform(_vertices[i], turn);
            var k = Eye / (Eye - v.Z);
            _projected[i] = center + new Vector2(v.X, -v.Y) * size * k;
            _depth[i] = v.Z;
        }
        foreach (var (a, b) in _edges)
        {
            // Nearer lines are brighter, so the shape reads as solid.
            var near = Math.Clamp(0.55f + 0.45f * (_depth[a] + _depth[b]) / 2f, 0.15f, 1f);
            Line(_projected[a], _projected[b], near, w, h);
        }

        var color = Ink();
        for (var i = 0; i < _ink.Length; i++)
        {
            var a = Math.Min(_ink[i], 1f);
            var o = i * 4;
            // Premultiplied BGRA.
            _pixels[o] = (byte)(color.B * a);
            _pixels[o + 1] = (byte)(color.G * a);
            _pixels[o + 2] = (byte)(color.R * a);
            _pixels[o + 3] = (byte)(255 * a);
        }
        using (var stream = _bitmap.PixelBuffer.AsStream())
        {
            stream.Write(_pixels, 0, _pixels.Length);
        }
        _bitmap.Invalidate();
    }

    private Color Ink() =>
        Application.Current.Resources.TryGetValue(
            ActualTheme == ElementTheme.Light ? "SystemAccentColorDark1" : "SystemAccentColorLight2", out var c) && c is Color color
            ? color
            : ActualTheme == ElementTheme.Light ? Color.FromArgb(255, 0, 95, 184) : Color.FromArgb(255, 153, 235, 255);

    /// <summary>An antialiased line (Xiaolin Wu), added to the ink buffer.</summary>
    private void Line(Vector2 p0, Vector2 p1, float strength, int w, int h)
    {
        float x0 = p0.X, y0 = p0.Y, x1 = p1.X, y1 = p1.Y;
        var steep = Math.Abs(y1 - y0) > Math.Abs(x1 - x0);
        if (steep)
        {
            (x0, y0) = (y0, x0);
            (x1, y1) = (y1, x1);
        }
        if (x0 > x1)
        {
            (x0, x1) = (x1, x0);
            (y0, y1) = (y1, y0);
        }
        var dx = x1 - x0;
        var gradient = dx < 1e-4f ? 1f : (y1 - y0) / dx;
        var start = (int)MathF.Round(x0);
        var end = (int)MathF.Round(x1);
        var y = y0 + gradient * (start - x0);
        for (var x = start; x <= end; x++, y += gradient)
        {
            var yi = (int)MathF.Floor(y);
            var f = y - yi;
            Plot(steep, x, yi, (1 - f) * strength, w, h);
            Plot(steep, x, yi + 1, f * strength, w, h);
        }
    }

    private void Plot(bool steep, int x, int y, float c, int w, int h)
    {
        if (steep)
        {
            (x, y) = (y, x);
        }
        if ((uint)x < (uint)w && (uint)y < (uint)h)
        {
            _ink[y * w + x] += c;
        }
    }
}
