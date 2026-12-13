namespace Senso.Services;

/// <summary>
/// A choice of the profile picker: its key, what it shows and, for a
/// controller, its product, whose photo the picker shows.
/// </summary>
public sealed record EditTarget(string Key, string Label, string? Product = null);

/// <summary>
/// Profiles as the engine reads them: the default one is <c>core.ini</c>,
/// game profiles are <c>profiles\NAME.ini</c>, and each controller may have
/// <c>controllers\SERIAL.ini</c> (key <c>@SERIAL</c> here). Game profiles and
/// controllers inherit every key they do not set from the default; for a
/// controller the engine applies core.ini, then its file, then the running
/// game's profile.
/// </summary>
public static class ProfileStore
{
    public const string Default = "Predefinito";

    private const string ControllerPrefix = "@";

    public static bool IsController(string name) => name.StartsWith(ControllerPrefix, StringComparison.Ordinal);

    public static string ControllerKey(string serial) => ControllerPrefix + serial;

    public static string SerialOf(string name) => name[ControllerPrefix.Length..];

    /// <summary>The list of profiles or their files changed.</summary>
    public static event Action? Changed;

    /// <summary>The profile the editing pages show.</summary>
    public static event Action? EditingChanged;

    private static string _editing = Default;

    public static string Editing
    {
        get => _editing;
        set
        {
            if (_editing != value)
            {
                _editing = value;
                EditingChanged?.Invoke();
            }
        }
    }

    public static IReadOnlyList<string> Names()
    {
        var list = new List<string> { Default };
        if (Directory.Exists(Paths.Profiles))
        {
            list.AddRange(Directory.GetFiles(Paths.Profiles, "*.ini")
                .Select(Path.GetFileNameWithoutExtension)
                .OfType<string>()
                .Order(StringComparer.CurrentCultureIgnoreCase));
        }
        return list;
    }

    public static string FileOf(string name) =>
        name == Default ? Paths.Core
        : IsController(name) ? Path.Combine(Paths.Controllers, SerialOf(name) + ".ini")
        : Path.Combine(Paths.Profiles, name + ".ini");

    /// <summary>
    /// What the picker offers: the default, the controllers connected or
    /// with settings of their own, then the game profiles.
    /// </summary>
    public static IReadOnlyList<EditTarget> Targets()
    {
        var list = new List<EditTarget> { new(Default, "Predefinito · tutti i controller") };
        var connected = EngineClient.Status?.Devices ?? [];
        var serials = connected.Select(d => d.Serial).Where(s => s.Length > 0).ToList();
        if (Directory.Exists(Paths.Controllers))
        {
            serials.AddRange(Directory.GetFiles(Paths.Controllers, "*.ini")
                .Select(Path.GetFileNameWithoutExtension)
                .OfType<string>()
                .Where(s => !serials.Contains(s)));
        }
        list.AddRange(serials.Select(s => new EditTarget(ControllerKey(s), Label(ControllerKey(s)), ProductOf(ControllerKey(s)) ?? "Controller")));
        list.AddRange(Names().Skip(1).Select(n => new EditTarget(n, $"Gioco · {n}")));
        return list;
    }

    /// <summary>How a profile or controller is shown.</summary>
    public static string Label(string name)
    {
        if (!IsController(name))
        {
            return name;
        }
        var serial = SerialOf(name);
        var device = EngineClient.Status?.Devices.FirstOrDefault(d => d.Serial == serial);
        var product = device?.Product ?? Own(name, "name") ?? "Controller";
        var tail = serial.Length > 4 ? serial[^4..].ToUpperInvariant() : serial.ToUpperInvariant();
        var shown = CustomName(serial) ?? $"{product} · {tail}";
        return shown + (device is null ? " (scollegato)" : "");
    }

    /// <summary>Keys of a controller's file that describe it rather than set it up.</summary>
    private static readonly string[] IdentityKeys = ["name", "label"];

    /// <summary>True when a controller's file sets anything beyond its names.</summary>
    public static bool HasOwnSettings(string name) =>
        File.Exists(FileOf(name))
        && Ini.ReadFile(FileOf(name)).Split('\n')
            .Select(l => Ini.Split(l.TrimEnd('\r')))
            .Any(kv => kv is { } p && !IdentityKeys.Contains(p.Key));

    /// <summary>Drops a controller's own settings, keeping its names.</summary>
    public static void ResetController(string name)
    {
        var path = FileOf(name);
        if (!IsController(name) || !File.Exists(path))
        {
            return;
        }
        var text = Ini.ReadFile(path);
        var kept = text.Split('\n')
            .Where(l => Ini.Split(l.TrimEnd('\r')) is { } kv && IdentityKeys.Contains(kv.Key))
            .Select(l => l.TrimEnd('\r'));
        File.WriteAllText(path, string.Join("\n", kept) + "\n");
        Changed?.Invoke();
    }

    /// <summary>The name the user gave a controller, if any.</summary>
    public static string? CustomName(string serial) =>
        Own(ControllerKey(serial), "label") is { Length: > 0 } label ? label : null;

    /// <summary>Names a controller; empty or null goes back to the model name.</summary>
    public static void SetCustomName(string serial, string? label)
    {
        label = label?.Trim().Replace("\n", " ").Replace("\r", "");
        Set(ControllerKey(serial), "label", string.IsNullOrEmpty(label) ? null : label);
    }

    /// <summary>
    /// The product of the controller being edited ("DualShock 4",
    /// "DualSense", ...), or null for the default and game profiles, which
    /// apply to every model.
    /// </summary>
    public static string? EditingProduct() => IsController(Editing) ? ProductOf(Editing) : null;

    private static string? ProductOf(string name)
    {
        var serial = SerialOf(name);
        return EngineClient.Status?.Devices.FirstOrDefault(d => d.Serial == serial)?.Product
            ?? Own(name, "name");
    }

    /// <summary>
    /// False only when a DualShock 4 is being edited: it has no player
    /// lights and no adaptive triggers.
    /// </summary>
    public static bool EditingHasDualSenseFeatures() =>
        EditingProduct()?.StartsWith("DualShock", StringComparison.OrdinalIgnoreCase) != true;

    /// <summary>The controller whose live values the editors show.</summary>
    public static string? PreviewSerial(EngineStatus? s) =>
        IsController(Editing) ? SerialOf(Editing) : s?.Devices.FirstOrDefault()?.Serial;

    /// <summary>
    /// True when the values the game gets for the previewed controller come
    /// from what is being edited, with no game profile on top.
    /// </summary>
    public static bool PreviewMatchesEditing(EngineStatus? s) =>
        (s?.Profile ?? Default) == Editing || (IsController(Editing) && s?.Profile is null);

    /// <summary>Text the engine sees for a profile: default keys, then its own.</summary>
    public static string Effective(string name)
    {
        var core = Ini.ReadFile(Paths.Core);
        return name == Default ? core : core + "\n" + Ini.ReadFile(FileOf(name));
    }

    /// <summary>
    /// A controller's file starts with its name, so the picker can show it
    /// while it is not connected.
    /// </summary>
    private static void EnsureControllerFile(string name)
    {
        var path = FileOf(name);
        if (!IsController(name) || File.Exists(path))
        {
            return;
        }
        Directory.CreateDirectory(Paths.Controllers);
        var serial = SerialOf(name);
        var product = EngineClient.Status?.Devices.FirstOrDefault(d => d.Serial == serial)?.Product ?? "Controller";
        File.WriteAllText(path, $"name={product}\n");
    }

    public static string? Get(string name, string key) => Ini.Get(Effective(name), key);

    /// <summary>The key as set by the profile itself, without inheritance.</summary>
    public static string? Own(string name, string key) => Ini.Get(Ini.ReadFile(FileOf(name)), key);

    public static void Set(string name, string key, string? value)
    {
        EnsureControllerFile(name);
        Ini.SetInFile(FileOf(name), key, value);
        Changed?.Invoke();
    }

    /// <summary>Removes the keys of a group (e.g. <c>left.</c>) from a game profile.</summary>
    public static void Inherit(string name, string prefix)
    {
        if (name == Default)
        {
            return;
        }
        var path = FileOf(name);
        if (!File.Exists(path))
        {
            return;
        }
        var text = Ini.ReadFile(path);
        foreach (var line in text.Split('\n'))
        {
            if (Ini.Split(line.TrimEnd('\r')) is { } kv && kv.Key.StartsWith(prefix, StringComparison.Ordinal))
            {
                text = Ini.Set(text, kv.Key, null);
            }
        }
        File.WriteAllText(path, text);
        Changed?.Invoke();
    }

    public static bool IsValidName(string name) =>
        !string.IsNullOrWhiteSpace(name)
        && name != Default
        && name.IndexOfAny(Path.GetInvalidFileNameChars()) < 0
        && name.Trim() == name;

    public static void Create(string name, IEnumerable<string> exes)
    {
        Directory.CreateDirectory(Paths.Profiles);
        File.WriteAllText(FileOf(name), $"exe={string.Join("; ", exes)}\n");
        Changed?.Invoke();
    }

    public static void Delete(string name)
    {
        if (name == Default)
        {
            return;
        }
        File.Delete(FileOf(name));
        if (Editing == name)
        {
            Editing = Default;
        }
        Changed?.Invoke();
    }

    public static void Rename(string from, string to)
    {
        File.Move(FileOf(from), FileOf(to));
        if (Editing == from)
        {
            Editing = to;
        }
        Changed?.Invoke();
    }

    public static IReadOnlyList<string> Exes(string name) =>
        (Own(name, "exe") ?? "")
            .Split([';', ','], StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
}
