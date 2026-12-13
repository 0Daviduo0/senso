using System.Diagnostics;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Senso.Services;
using Windows.Storage.Pickers;

namespace Senso.Pages;

public sealed partial class ProfilesPage : Page
{
    private bool _loading;
    private string _selected = ProfileStore.Default;
    private List<string> _processes = [];

    public ProfilesPage()
    {
        InitializeComponent();
        Loaded += (_, _) => Fill();
    }

    private bool IsDefault => _selected == ProfileStore.Default;

    private void Fill()
    {
        _loading = true;
        var names = ProfileStore.Names();
        List.ItemsSource = names;
        if (!names.Contains(_selected))
        {
            _selected = ProfileStore.Default;
        }
        List.SelectedItem = _selected;
        _loading = false;
        ShowSelected();
    }

    private void ShowSelected()
    {
        _loading = true;
        NameText.Text = _selected;
        GameFields.Visibility = IsDefault ? Visibility.Collapsed : Visibility.Visible;
        DeleteButton.Visibility = GameFields.Visibility;
        AntiCheatSwitch.Visibility = GameFields.Visibility;
        AntiCheatHint.Visibility = GameFields.Visibility;
        // The default's mode is the switch on the Dispositivi page: one
        // place to change it.
        ModeBox.Visibility = GameFields.Visibility;
        DefaultHint.Visibility = IsDefault ? Visibility.Visible : Visibility.Collapsed;
        RenameBox.Text = _selected;
        ExeBox.Text = string.Join("; ", ProfileStore.Exes(_selected));

        var modes = IsDefault
            ? new[] { ("Controller virtuale", "1"), ("Passthrough", "0") }
            : new[] { ("Come il Predefinito", ""), ("Controller virtuale", "virtual"), ("Passthrough", "passthrough") };
        ModeBox.Items.Clear();
        foreach (var (label, tag) in modes)
        {
            ModeBox.Items.Add(new ComboBoxItem { Content = label, Tag = tag });
        }
        var current = IsDefault
            ? (ProfileStore.Own(_selected, "virtual") == "1" ? "1" : "0")
            : ProfileStore.Own(_selected, "mode") ?? "";
        ModeBox.SelectedItem = ModeBox.Items.OfType<ComboBoxItem>().FirstOrDefault(i => (string)i.Tag == current)
            ?? ModeBox.Items[0];
        AntiCheatSwitch.IsOn = ProfileStore.Own(_selected, "anticheat") == "ignore";
        _loading = false;
    }

    private void OnSelected(object sender, SelectionChangedEventArgs e)
    {
        if (!_loading && List.SelectedItem is string name)
        {
            _selected = name;
            ShowSelected();
        }
    }

    private void OnModeChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_loading || ModeBox.SelectedItem is not ComboBoxItem { Tag: string tag })
        {
            return;
        }
        if (IsDefault)
        {
            ProfileStore.Set(_selected, "virtual", tag);
        }
        else
        {
            ProfileStore.Set(_selected, "mode", tag.Length == 0 ? null : tag);
        }
    }

    private void OnAntiCheatToggled(object sender, RoutedEventArgs e)
    {
        if (!_loading)
        {
            ProfileStore.Set(_selected, "anticheat", AntiCheatSwitch.IsOn ? "ignore" : null);
        }
    }

    private void SaveExes(IEnumerable<string> exes)
    {
        var list = exes.Select(x => x.Trim()).Where(x => x.Length > 0)
            .Distinct(StringComparer.OrdinalIgnoreCase).ToList();
        ProfileStore.Set(_selected, "exe", string.Join("; ", list));
        ExeBox.Text = string.Join("; ", list);
    }

    private void OnExeLostFocus(object sender, RoutedEventArgs e)
    {
        if (!IsDefault)
        {
            SaveExes(ExeBox.Text.Split([';', ',']));
        }
    }

    private void AddExe(string exe)
    {
        exe = Path.GetFileName(exe.Trim());
        if (exe.Length == 0)
        {
            return;
        }
        if (!exe.EndsWith(".exe", StringComparison.OrdinalIgnoreCase))
        {
            exe += ".exe";
        }
        SaveExes(ProfileStore.Exes(_selected).Append(exe));
    }

    private static List<string> RunningProcesses() =>
        Process.GetProcesses()
            .Select(p => p.ProcessName + ".exe")
            .Distinct(StringComparer.OrdinalIgnoreCase)
            .Order(StringComparer.OrdinalIgnoreCase)
            .ToList();

    private void OnProcessFocus(object sender, RoutedEventArgs e)
    {
        _processes = RunningProcesses();
        ProcessBox.ItemsSource = _processes;
    }

    private void OnProcessTextChanged(AutoSuggestBox sender, AutoSuggestBoxTextChangedEventArgs args)
    {
        if (args.Reason == AutoSuggestionBoxTextChangeReason.UserInput)
        {
            sender.ItemsSource = _processes
                .Where(p => p.Contains(sender.Text, StringComparison.OrdinalIgnoreCase))
                .ToList();
        }
    }

    private void OnProcessSubmitted(AutoSuggestBox sender, AutoSuggestBoxQuerySubmittedEventArgs args)
    {
        AddExe(args.ChosenSuggestion as string ?? args.QueryText);
        sender.Text = "";
    }

    private async void OnBrowse(object sender, RoutedEventArgs e)
    {
        var picker = new FileOpenPicker { SuggestedStartLocation = PickerLocationId.ComputerFolder };
        picker.FileTypeFilter.Add(".exe");
        WinRT.Interop.InitializeWithWindow.Initialize(
            picker, WinRT.Interop.WindowNative.GetWindowHandle(MainWindow.Instance));
        if (await picker.PickSingleFileAsync() is { } file)
        {
            AddExe(file.Name);
        }
    }

    private async void OnNew(object sender, RoutedEventArgs e)
    {
        var name = new TextBox { Header = "Nome del profilo", PlaceholderText = "Elden Ring" };
        var exe = new AutoSuggestBox
        {
            Header = "Eseguibile del gioco",
            PlaceholderText = "eldenring.exe",
        };
        var processes = RunningProcesses();
        exe.TextChanged += (s, a) =>
        {
            if (a.Reason == AutoSuggestionBoxTextChangeReason.UserInput)
            {
                s.ItemsSource = processes.Where(p => p.Contains(s.Text, StringComparison.OrdinalIgnoreCase)).ToList();
            }
        };
        var error = new TextBlock
        {
            Foreground = (Microsoft.UI.Xaml.Media.Brush)Application.Current.Resources["SystemFillColorCriticalBrush"],
            TextWrapping = TextWrapping.Wrap,
        };
        var panel = new StackPanel { Spacing = 12, MinWidth = 360 };
        panel.Children.Add(name);
        panel.Children.Add(exe);
        panel.Children.Add(error);
        var dialog = new ContentDialog
        {
            XamlRoot = XamlRoot,
            Title = "Nuovo profilo",
            Content = panel,
            PrimaryButtonText = "Crea",
            CloseButtonText = "Annulla",
            DefaultButton = ContentDialogButton.Primary,
            RequestedTheme = AppSettings.ElementTheme,
        };
        dialog.PrimaryButtonClick += (_, a) =>
        {
            var n = name.Text.Trim();
            if (!ProfileStore.IsValidName(n))
            {
                error.Text = "Nome non valido.";
                a.Cancel = true;
            }
            else if (ProfileStore.Names().Contains(n, StringComparer.OrdinalIgnoreCase))
            {
                error.Text = "Esiste già un profilo con questo nome.";
                a.Cancel = true;
            }
        };
        if (await dialog.ShowAsync() != ContentDialogResult.Primary)
        {
            return;
        }
        var newName = name.Text.Trim();
        var exes = exe.Text.Trim().Length == 0 ? [] : new[] { Path.GetFileName(exe.Text.Trim()) };
        ProfileStore.Create(newName, exes);
        _selected = newName;
        ProfileStore.Editing = newName;
        Fill();
    }

    private void OnRename(object sender, RoutedEventArgs e)
    {
        var to = RenameBox.Text.Trim();
        if (to == _selected || !ProfileStore.IsValidName(to)
            || ProfileStore.Names().Contains(to, StringComparer.OrdinalIgnoreCase))
        {
            RenameBox.Text = _selected;
            return;
        }
        ProfileStore.Rename(_selected, to);
        _selected = to;
        Fill();
    }

    private async void OnDelete(object sender, RoutedEventArgs e)
    {
        var dialog = new ContentDialog
        {
            XamlRoot = XamlRoot,
            Title = $"Eliminare «{_selected}»?",
            Content = "Le sue impostazioni vengono cancellate. Il gioco userà il profilo Predefinito.",
            PrimaryButtonText = "Elimina",
            CloseButtonText = "Annulla",
            DefaultButton = ContentDialogButton.Close,
            RequestedTheme = AppSettings.ElementTheme,
        };
        if (await dialog.ShowAsync() == ContentDialogResult.Primary)
        {
            ProfileStore.Delete(_selected);
            _selected = ProfileStore.Default;
            Fill();
        }
    }
}
