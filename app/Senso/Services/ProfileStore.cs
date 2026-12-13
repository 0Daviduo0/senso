namespace Senso.Services;

/// <summary>
/// Profiles as the engine reads them: the default one is <c>core.ini</c>,
/// game profiles are <c>profiles\NAME.ini</c>. A game profile inherits every
/// key it does not set from the default.
/// </summary>
public static class ProfileStore
{
    public const string Default = "Predefinito";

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
        name == Default ? Paths.Core : Path.Combine(Paths.Profiles, name + ".ini");

    /// <summary>Text the engine sees for a profile: default keys, then its own.</summary>
    public static string Effective(string name)
    {
        var core = Ini.ReadFile(Paths.Core);
        return name == Default ? core : core + "\n" + Ini.ReadFile(FileOf(name));
    }

    public static string? Get(string name, string key) => Ini.Get(Effective(name), key);

    /// <summary>The key as set by the profile itself, without inheritance.</summary>
    public static string? Own(string name, string key) => Ini.Get(Ini.ReadFile(FileOf(name)), key);

    public static void Set(string name, string key, string? value)
    {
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
