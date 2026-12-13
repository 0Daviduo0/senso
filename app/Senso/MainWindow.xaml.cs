using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media.Animation;
using Senso.Pages;
using Senso.Services;

namespace Senso;

public sealed partial class MainWindow : Window
{
    public static MainWindow? Instance { get; private set; }

    public MainWindow()
    {
        InitializeComponent();
        Instance = this;
        ExtendsContentIntoTitleBar = true;
        SetTitleBar(AppTitleBar);
        AppWindow.TitleBar.PreferredHeightOption = TitleBarHeightOption.Tall;
        AppWindow.Resize(new Windows.Graphics.SizeInt32(1100, 760));
        // Taskbar, Alt+Tab and title bar show the app's own icon.
        var icon = Path.Combine(AppContext.BaseDirectory, "Assets", "Senso.ico");
        if (File.Exists(icon))
        {
            AppWindow.SetIcon(icon);
        }
        AppIcon.Source = new Microsoft.UI.Xaml.Media.Imaging.BitmapImage(
            new Uri(Path.Combine(AppContext.BaseDirectory, "Assets", "Senso.png")));
        ApplyTheme();
        AppSettings.ThemeChanged += ApplyTheme;
        EngineClient.Start(DispatcherQueue);
        ProfileStore.Changed += FillEditing;
        ProfileStore.EditingChanged += FillEditing;
        EngineClient.StatusChanged += OnStatus;
        FillEditing();
        Nav.SelectedItem = Nav.MenuItems[0];
    }

    private string _devices = "";

    /// <summary>Refills the picker only when the controllers connected change.</summary>
    private void OnStatus(EngineStatus? s)
    {
        var devices = string.Join(",", s?.Devices.Select(d => d.Serial + d.Product) ?? []);
        if (devices != _devices)
        {
            _devices = devices;
            FillEditing();
        }
    }

    /// <summary>
    /// The sidebar picker: the default, the controllers, the game profiles.
    /// The pages below it edit what it shows, and only what that controller has.
    /// </summary>
    private void FillEditing()
    {
        var targets = ProfileStore.Targets();
        var current = targets.FirstOrDefault(t => t.Key == ProfileStore.Editing) ?? targets[0];
        EditingLabel.Text = current.Label;
        EditingItem.Icon = Icon(current);

        // The gyro belongs to one controller that is connected.
        var serial = ProfileStore.IsController(ProfileStore.Editing) ? ProfileStore.SerialOf(ProfileStore.Editing) : null;
        var gyro = serial is not null && EngineClient.Status?.Devices.Any(d => d.Serial == serial) == true;
        GyroItem.Visibility = gyro ? Visibility.Visible : Visibility.Collapsed;
        if (!gyro && ReferenceEquals(Nav.SelectedItem, GyroItem))
        {
            Nav.SelectedItem = Nav.MenuItems[0];
        }
    }

    /// <summary>A controller's photo, or the icon of the default or a game profile.</summary>
    private static IconElement Icon(EditTarget t) => t.Product is { } product
        ? new ImageIcon { Source = Controls.ControllerArt.Photo(product) }
        : new FontIcon { Glyph = Controls.ControllerArt.Glyph(t.Key) };

    /// <summary>The picker item opens a menu of what can be edited.</summary>
    private void OnItemInvoked(NavigationView sender, NavigationViewItemInvokedEventArgs args)
    {
        if (!ReferenceEquals(args.InvokedItemContainer, EditingItem))
        {
            return;
        }
        var menu = new MenuFlyout { Placement = Microsoft.UI.Xaml.Controls.Primitives.FlyoutPlacementMode.RightEdgeAlignedTop };
        var targets = ProfileStore.Targets();
        for (var i = 0; i < targets.Count; i++)
        {
            var t = targets[i];
            // Separate the default, the controllers and the game profiles.
            if (i > 0 && (t.Product is null) != (targets[i - 1].Product is null))
            {
                menu.Items.Add(new MenuFlyoutSeparator());
            }
            var item = new RadioMenuFlyoutItem
            {
                Text = t.Label,
                Icon = Icon(t),
                IsChecked = t.Key == ProfileStore.Editing,
                GroupName = "editing",
            };
            item.Click += (_, _) => ProfileStore.Editing = t.Key;
            menu.Items.Add(item);
        }
        menu.ShowAt(EditingItem);
    }

    /// <summary>Edits <paramref name="serial"/>'s settings, from the Dispositivi page.</summary>
    public void EditController(string serial)
    {
        ProfileStore.Editing = ProfileStore.ControllerKey(serial);
        Nav.SelectedItem = Nav.MenuItems.OfType<NavigationViewItem>().First(i => (string)i.Tag == "sticks");
    }

    /// <summary>
    /// The pane follows the width (Auto: minimal below 641 epx, compact
    /// below 1008, expanded above). Expanded opens it again after a narrow
    /// spell closed it; minimal leaves the floating menu button a strip of
    /// its own, above the page title.
    /// </summary>
    private void OnDisplayModeChanged(NavigationView sender, NavigationViewDisplayModeChangedEventArgs args)
    {
        if (args.DisplayMode == NavigationViewDisplayMode.Expanded)
        {
            sender.IsPaneOpen = true;
        }
        ContentFrame.Margin = args.DisplayMode == NavigationViewDisplayMode.Minimal
            ? new Thickness(0, 40, 0, 0)
            : new Thickness(0);
    }

    private void ApplyTheme()
    {
        Root.RequestedTheme = AppSettings.ElementTheme;
    }

    private void OnNavigate(NavigationView sender, NavigationViewSelectionChangedEventArgs args)
    {
        var page = args.IsSettingsSelected
            ? typeof(SettingsPage)
            : (args.SelectedItem as NavigationViewItem)?.Tag switch
            {
                "sticks" => typeof(SticksPage),
                "triggers" => typeof(TriggersPage),
                "light" => typeof(LightPage),
                "gyro" => typeof(GyroPage),
                "profiles" => typeof(ProfilesPage),
                _ => typeof(DevicePage),
            };
        try
        {
            ContentFrame.Navigate(page, null, new EntranceNavigationTransitionInfo());
        }
        catch (Exception e)
        {
            App.Log(e);
        }
    }
}
