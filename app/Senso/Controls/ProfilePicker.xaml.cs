using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Senso.Services;

namespace Senso.Controls;

/// <summary>Chooses <see cref="ProfileStore.Editing"/>.</summary>
public sealed partial class ProfilePicker : UserControl
{
    private bool _filling;

    public ProfilePicker()
    {
        InitializeComponent();
        Loaded += (_, _) =>
        {
            ProfileStore.Changed += Fill;
            ProfileStore.EditingChanged += Fill;
            Fill();
        };
        Unloaded += (_, _) =>
        {
            ProfileStore.Changed -= Fill;
            ProfileStore.EditingChanged -= Fill;
        };
    }

    private void Fill()
    {
        _filling = true;
        var names = ProfileStore.Names();
        Box.ItemsSource = names;
        Box.SelectedItem = names.Contains(ProfileStore.Editing) ? ProfileStore.Editing : ProfileStore.Default;
        Hint.Text = ProfileStore.Editing == ProfileStore.Default
            ? "Vale quando nessun gioco con un profilo è aperto, e fa da base per i profili dei giochi."
            : "I valori non impostati in questo profilo vengono dal profilo Predefinito.";
        _filling = false;
    }

    private void OnSelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (!_filling && Box.SelectedItem is string name)
        {
            ProfileStore.Editing = name;
        }
    }
}
