using System.IO.Pipes;
using System.Text.Json;
using Microsoft.UI.Dispatching;

namespace Senso.Services;

public sealed record DeviceStatus(
    string Serial,
    string Product,
    string Transport,
    int? Battery,
    bool Charging,
    int Rate,
    bool Virtual,
    int? Signal);

/// <summary>
/// Gyro and accelerometer of one controller: raw gyro (pitch, yaw, roll),
/// its rate in degrees per second, acceleration in g (x, y, z), the bias in
/// use and whether Senso measured it.
/// </summary>
public sealed record Motion(
    string Serial,
    short[] RawGyro,
    double[] Dps,
    double[] G,
    short[] Bias,
    bool UserBias);

public sealed record EngineStatus(
    string Version,
    string? Profile,
    bool Virtual,
    bool DefaultVirtual,
    string? VirtualUnavailable,
    string? ForcedBy,
    IReadOnlyList<DeviceStatus> Devices);

/// <summary>
/// Reads the engine's status and live values from <c>\\.\pipe\senso</c>,
/// reconnecting while the engine is not running. Events are raised on the
/// UI thread.
/// </summary>
public static class EngineClient
{
    /// <summary>New status, or null when the engine is not reachable.</summary>
    public static event Action<EngineStatus?>? StatusChanged;

    /// <summary>Serial, raw and shaped <c>[lx, ly, rx, ry, l2, r2]</c>.</summary>
    public static event Action<string, byte[], byte[]>? Live;

    /// <summary>Gyro and accelerometer, up to 60 times a second.</summary>
    public static event Action<Motion>? MotionChanged;

    public static EngineStatus? Status { get; private set; }

    private static DispatcherQueue? _ui;

    public static void Start(DispatcherQueue ui)
    {
        if (_ui is not null)
        {
            return;
        }
        _ui = ui;
        var thread = new Thread(Run) { IsBackground = true, Name = "senso-pipe" };
        thread.Start();
    }

    private static void Run()
    {
        while (true)
        {
            try
            {
                using var pipe = new NamedPipeClientStream(".", "senso", PipeDirection.In);
                pipe.Connect(1000);
                using var reader = new StreamReader(pipe);
                while (reader.ReadLine() is { } line)
                {
                    Handle(line);
                }
            }
            catch (TimeoutException)
            {
            }
            catch (IOException)
            {
            }
            if (Status is not null)
            {
                Post(() =>
                {
                    Status = null;
                    StatusChanged?.Invoke(null);
                });
            }
            Thread.Sleep(1000);
        }
    }

    private static void Post(Action a) => _ui?.TryEnqueue(() => a());

    private static void Handle(string line)
    {
        try
        {
            using var doc = JsonDocument.Parse(line);
            var root = doc.RootElement;
            switch (root.GetProperty("type").GetString())
            {
                case "status":
                    var status = ParseStatus(root);
                    Post(() =>
                    {
                        Status = status;
                        StatusChanged?.Invoke(status);
                    });
                    break;
                case "live":
                    var serial = root.GetProperty("serial").GetString() ?? "";
                    var raw = Bytes(root.GetProperty("raw"));
                    var shaped = Bytes(root.GetProperty("shaped"));
                    Post(() => Live?.Invoke(serial, raw, shaped));
                    break;
                case "motion":
                    var motion = new Motion(
                        root.GetProperty("serial").GetString() ?? "",
                        root.GetProperty("raw").EnumerateArray().Select(v => v.GetInt16()).ToArray(),
                        Doubles(root.GetProperty("dps")),
                        Doubles(root.GetProperty("g")),
                        root.GetProperty("bias").EnumerateArray().Select(v => v.GetInt16()).ToArray(),
                        root.GetProperty("userBias").GetBoolean());
                    Post(() => MotionChanged?.Invoke(motion));
                    break;
            }
        }
        catch (Exception e) when (e is JsonException or KeyNotFoundException or InvalidOperationException)
        {
        }
    }

    private static double[] Doubles(JsonElement e) => e.EnumerateArray().Select(v => v.GetDouble()).ToArray();

    private static byte[] Bytes(JsonElement e) => e.EnumerateArray().Select(v => v.GetByte()).ToArray();

    private static string? Str(JsonElement e, string name) =>
        e.TryGetProperty(name, out var v) && v.ValueKind == JsonValueKind.String ? v.GetString() : null;

    private static EngineStatus ParseStatus(JsonElement r)
    {
        var devices = r.GetProperty("devices").EnumerateArray().Select(d => new DeviceStatus(
            Str(d, "serial") ?? "",
            Str(d, "product") ?? "Controller",
            Str(d, "transport") ?? "",
            d.GetProperty("battery").ValueKind == JsonValueKind.Number ? d.GetProperty("battery").GetInt32() : null,
            d.GetProperty("charging").GetBoolean(),
            d.GetProperty("rate").GetInt32(),
            d.GetProperty("virtual").GetBoolean(),
            d.TryGetProperty("signal", out var sig) && sig.ValueKind == JsonValueKind.Number ? sig.GetInt32() : null)).ToList();
        return new EngineStatus(
            Str(r, "version") ?? "",
            Str(r, "profile"),
            r.GetProperty("virtual").GetBoolean(),
            r.GetProperty("defaultVirtual").GetBoolean(),
            Str(r, "virtualUnavailable"),
            Str(r, "forcedBy"),
            devices);
    }

    /// <summary>Starts the engine if it is not running.</summary>
    public static bool StartEngine()
    {
        if (Paths.Engine is not { } exe)
        {
            return false;
        }
        System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo(exe) { UseShellExecute = true });
        return true;
    }
}
