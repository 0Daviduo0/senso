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
        ApplyTheme();
        AppSettings.ThemeChanged += ApplyTheme;
        EngineClient.Start(DispatcherQueue);
        Nav.SelectedItem = Nav.MenuItems[0];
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
