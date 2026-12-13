using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Senso.Services;

namespace Senso.Controls;

/// <summary>
/// Shows what the page edits, as chosen in the sidebar
/// (<see cref="ProfileStore.Editing"/>): the default, one controller, or a
/// game profile, with how it layers on the others.
/// </summary>
public sealed partial class ProfilePicker : UserControl
{
    private string _devices = "";

    public ProfilePicker()
    {
        InitializeComponent();
        Loaded += (_, _) =>
        {
            ProfileStore.Changed += Fill;
            ProfileStore.EditingChanged += Fill;
            EngineClient.StatusChanged += OnStatus;
            Fill();
        };
        Unloaded += (_, _) =>
        {
            ProfileStore.Changed -= Fill;
            ProfileStore.EditingChanged -= Fill;
            EngineClient.StatusChanged -= OnStatus;
        };
    }

    /// <summary>Refills only when the controllers connected change.</summary>
    private void OnStatus(EngineStatus? s)
    {
        var devices = string.Join(",", s?.Devices.Select(d => d.Serial + d.Product) ?? []);
        if (devices != _devices)
        {
            _devices = devices;
            Fill();
        }
    }

    private void Fill()
    {
        var editing = ProfileStore.Editing;
        var target = ProfileStore.Targets().FirstOrDefault(t => t.Key == editing);
        Title.Text = target?.Label ?? editing;
        Photo.Source = ControllerArt.PhotoOrNone(target?.Product);
        Photo.Visibility = ControllerArt.ShowIf(target?.Product);
        Icon.Glyph = ControllerArt.Glyph(editing);
        Icon.Visibility = ControllerArt.HideIf(target?.Product);
        ResetButton.Visibility = ProfileStore.IsController(editing) && ProfileStore.HasOwnSettings(editing)
            ? Visibility.Visible
            : Visibility.Collapsed;
        Hint.Text = editing == ProfileStore.Default
            ? "Vale per ogni controller senza impostazioni proprie, quando nessun gioco con un profilo è aperto, e fa da base per tutto il resto. Scegli un controller nella barra a lato per modificare solo quello."
            : ProfileStore.IsController(editing)
                ? "Solo per questo controller. I valori non impostati vengono dal Predefinito; un profilo di gioco aperto li sovrascrive."
                : "Profilo di gioco. I valori non impostati vengono dal Predefinito o dal controller.";
    }

    private void OnReset(object sender, RoutedEventArgs e)
    {
        ProfileStore.ResetController(ProfileStore.Editing);
    }
}
