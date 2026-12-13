using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Senso.Services;

namespace Senso.Controls;

/// <summary>
/// Title of a page that edits what the sidebar picker chose
/// (<see cref="ProfileStore.Editing"/>). The picker already names it and
/// shows its picture, so the header only says how it layers on the others,
/// offers the reset of a controller's own settings, and warns when the
/// engine is in passthrough, where these settings do not reach games.
/// </summary>
public sealed partial class PageHeader : UserControl
{
    private string _devices = "";
    private bool? _virtual;

    public PageHeader()
    {
        InitializeComponent();
        Loaded += (_, _) =>
        {
            ProfileStore.Changed += Fill;
            ProfileStore.EditingChanged += Fill;
            EngineClient.StatusChanged += OnStatus;
            Fill();
            OnStatus(EngineClient.Status);
        };
        Unloaded += (_, _) =>
        {
            ProfileStore.Changed -= Fill;
            ProfileStore.EditingChanged -= Fill;
            EngineClient.StatusChanged -= OnStatus;
        };
    }

    public string Title
    {
        get => TitleText.Text;
        set => TitleText.Text = value;
    }

    /// <summary>False on a page whose settings apply in passthrough too.</summary>
    public bool NeedsVirtual { get; set; } = true;

    /// <summary>Updates only when the controllers or the mode change.</summary>
    private void OnStatus(EngineStatus? s)
    {
        var devices = string.Join(",", s?.Devices.Select(d => d.Serial + d.Product) ?? []);
        if (devices != _devices)
        {
            _devices = devices;
            Fill();
        }
        bool? mode = s?.Virtual;
        if (mode != _virtual)
        {
            _virtual = mode;
            PassthroughBar.IsOpen = NeedsVirtual && mode == false;
            PassthroughBar.Visibility = PassthroughBar.IsOpen ? Visibility.Visible : Visibility.Collapsed;
        }
    }

    private void Fill()
    {
        var editing = ProfileStore.Editing;
        ResetButton.Visibility = ProfileStore.IsController(editing) && ProfileStore.HasOwnSettings(editing)
            ? Visibility.Visible
            : Visibility.Collapsed;
        Hint.Text = editing == ProfileStore.Default
            ? "Predefinito: vale per ogni controller senza impostazioni proprie e fa da base ai profili di gioco."
            : ProfileStore.IsController(editing)
                ? "Solo questo controller. I valori non impostati vengono dal Predefinito; un profilo di gioco aperto li sovrascrive."
                : "Profilo di gioco. I valori non impostati vengono dal Predefinito o dal controller.";
    }

    private void OnReset(object sender, RoutedEventArgs e)
    {
        ProfileStore.ResetController(ProfileStore.Editing);
    }
}
