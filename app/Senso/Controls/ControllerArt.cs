using Microsoft.UI.Xaml.Media.Imaging;

namespace Senso.Controls;

/// <summary>
/// Photo and wireframe of each controller model, from Assets\Controllers
/// next to the app. Sources and licences: Assets\Controllers\CREDITS.md.
/// </summary>
public static class ControllerArt
{
    private static readonly string Folder = Path.Combine(AppContext.BaseDirectory, "Assets", "Controllers");

    /// <summary>The file name stem for a product name the engine reports.</summary>
    private static string Stem(string product) =>
        product.StartsWith("DualShock", StringComparison.OrdinalIgnoreCase) ? "dualshock4" : "dualsense";

    private static readonly Dictionary<string, BitmapImage> Photos = [];

    /// <summary>One image per model, shared by every view (UI thread only).</summary>
    public static BitmapImage Photo(string product)
    {
        var stem = Stem(product);
        if (!Photos.TryGetValue(stem, out var image))
        {
            image = new BitmapImage(new Uri(Path.Combine(Folder, stem + ".png")));
            Photos[stem] = image;
        }
        return image;
    }

    /// <summary>The default applies to all controllers; a game profile to a game.</summary>
    public static string Glyph(string key) => key == Services.ProfileStore.Default ? "\uE80F" : "";

    public static string WirePath(string product) => Path.Combine(Folder, Stem(product) + ".wire");
}
