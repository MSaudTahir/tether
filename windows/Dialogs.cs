using System;
using System.Collections.Generic;
using System.Linq;
using System.Threading.Tasks;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Windows.Storage.Pickers;

namespace Tether;

static class Dialogs
{
    static readonly AppModel Model = AppModel.Shared;

    public static async Task ShowError(XamlRoot root, string message)
    {
        var dialog = new ContentDialog
        {
            XamlRoot = root, Title = "Something Went Wrong", CloseButtonText = "OK",
            Content = new TextBlock { Text = message, TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true },
        };
        await ShowOne(dialog);
    }

    public static async Task ShowPair(XamlRoot root)
    {
        var pairAddress = new TextBox { Header = "Pairing IP:port", PlaceholderText = "192.168.1.20:37099" };
        var code = new TextBox { Header = "Pairing code", PlaceholderText = "123456" };
        var connect = new TextBox { Header = "IP:port", PlaceholderText = "192.168.1.20:41235" };
        var error = new TextBlock { TextWrapping = TextWrapping.Wrap, Foreground = Resource<Microsoft.UI.Xaml.Media.Brush>("SystemFillColorCriticalBrush") };
        var content = new StackPanel { Spacing = 12, Width = 400 };
        content.Children.Add(Heading("Pair"));
        content.Children.Add(pairAddress);
        content.Children.Add(code);
        content.Children.Add(Note("On the phone: Developer options → Wireless debugging → Pair device with pairing code. The phone and this PC must be on the same network."));
        content.Children.Add(Heading("Connect"));
        content.Children.Add(connect);
        content.Children.Add(Note("The IP address & port shown on the Wireless debugging screen. Already paired? Just fill this in."));
        content.Children.Add(error);

        var dialog = new ContentDialog
        {
            XamlRoot = root, Title = "Pair over Wi-Fi", Content = content,
            PrimaryButtonText = "Connect", CloseButtonText = "Cancel", DefaultButton = ContentDialogButton.Primary,
        };
        dialog.PrimaryButtonClick += async (_, args) =>
        {
            var deferral = args.GetDeferral();
            dialog.IsPrimaryButtonEnabled = false;
            error.Text = "";
            try
            {
                await Model.Pair(pairAddress.Text.Trim(), code.Text.Trim(), connect.Text.Trim());
            }
            catch (Exception e)
            {
                error.Text = e.Message;
                args.Cancel = true;
            }
            dialog.IsPrimaryButtonEnabled = true;
            deferral.Complete();
        };
        await ShowOne(dialog);
    }

    public static async Task ShowSettings(XamlRoot root)
    {
        var content = new StackPanel { Spacing = 20, Width = 480 };
        var dialog = new ContentDialog { XamlRoot = root, Title = "Settings", Content = new ScrollViewer { Content = content }, CloseButtonText = "Done" };

        var adb = new StackPanel { Spacing = 8 };
        adb.Children.Add(Heading("adb"));
        adb.Children.Add(new AdbPicker());
        content.Children.Add(adb);

        var mouse = new StackPanel { Spacing = 4 };
        mouse.Children.Add(Heading("Mouse"));
        var capture = new CheckBox { Content = "Capture the mouse", IsChecked = Model.Config.captureMouse };
        capture.Click += (_, _) => Model.SetCaptureMouse(capture.IsChecked == true);
        mouse.Children.Add(capture);
        mouse.Children.Add(Note("Sends the mouse as a real mouse, for games and apps that capture the pointer (Android 8+). Press Left Alt to release it. App windows turn on the phone's \"Force desktop mode\" developer option so the mouse appears in them."));
        content.Children.Add(mouse);

        var showing = new StackPanel { Spacing = 4 };
        showing.Children.Add(Heading("Mirroring and App Windows"));
        var audio = new CheckBox { Content = "Play phone audio on this PC", IsChecked = Model.Config.forwardAudio };
        audio.Click += (_, _) => Model.Save(Model.Config with { forwardAudio = audio.IsChecked == true });
        var screenOff = new CheckBox { Content = "Turn the phone's screen off while showing it", IsChecked = Model.Config.screenOff };
        screenOff.Click += (_, _) => Model.Save(Model.Config with { screenOff = screenOff.IsChecked == true });
        showing.Children.Add(audio);
        showing.Children.Add(screenOff);
        showing.Children.Add(Note("Audio needs Android 11 or newer. With the screen off, the phone stays private on your desk and saves battery; it still runs for Tether."));
        content.Children.Add(showing);

        var scrcpy = new StackPanel { Spacing = 8 };
        scrcpy.Children.Add(Heading("scrcpy"));
        var path = new TextBlock { TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true };
        var buttons = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        var useDownloaded = new Button { Content = "Use Downloaded scrcpy" };
        var choose = new Button { Content = "Choose scrcpy…" };
        buttons.Children.Add(useDownloaded);
        buttons.Children.Add(choose);
        scrcpy.Children.Add(path);
        scrcpy.Children.Add(buttons);
        content.Children.Add(scrcpy);
        void RenderScrcpy()
        {
            path.Text = $"In use: {Model.Core.ScrcpyPath() ?? "Not found"}";
            useDownloaded.Visibility = Model.Config.scrcpy != "" && Model.Core.BundledScrcpyVersion() != null ? Visibility.Visible : Visibility.Collapsed;
        }
        RenderScrcpy();
        useDownloaded.Click += (_, _) => { Model.Save(Model.Config with { scrcpy = "" }); RenderScrcpy(); };
        choose.Click += async (_, _) =>
        {
            if (await PickExe() is { } file) { Model.Save(Model.Config with { scrcpy = file }); RenderScrcpy(); }
        };

        var setup = new Button { Content = "Run Setup Again" };
        setup.Click += (_, _) => { dialog.Hide(); Model.RunSetupAgain(); };
        content.Children.Add(setup);

        await ShowOne(dialog);
    }

    /// Lets the user choose an .exe; null if cancelled.
    public static async Task<string?> PickExe()
    {
        var picker = new FileOpenPicker();
        picker.FileTypeFilter.Add(".exe");
        WinRT.Interop.InitializeWithWindow.Initialize(picker, WinRT.Interop.WindowNative.GetWindowHandle(App.Window));
        return (await picker.PickSingleFileAsync())?.Path;
    }

    static bool showing;

    /// WinUI allows one dialog at a time; later ones (e.g. a second error) are dropped.
    static async Task ShowOne(ContentDialog dialog)
    {
        if (showing) return;
        showing = true;
        try { await dialog.ShowAsync(); }
        finally { showing = false; }
    }

    public static TextBlock Heading(string text) => new() { Text = text, Style = Resource<Style>("BodyStrongTextBlockStyle") };

    public static TextBlock Note(string text) => new()
    {
        Text = text, TextWrapping = TextWrapping.Wrap, FontSize = 12, Foreground = Resource<Microsoft.UI.Xaml.Media.Brush>("TextFillColorSecondaryBrush"),
    };

    /// A WinUI style or brush by name. Looking it up with Application.Current.Resources[key] from C#
    /// only searches the app's own dictionary, not the merged and theme ones WinUI's live in.
    public static T Resource<T>(string key) =>
        Find(Application.Current.Resources, key) is T value ? value : throw new KeyNotFoundException(
            $"No resource named {key} (app resources: {Application.Current.Resources.Count} keys, merged: " +
            string.Join(", ", Application.Current.Resources.MergedDictionaries.Select(d => $"{d.GetType().Name}({d.Count} keys, {d.MergedDictionaries.Count} merged, {d.ThemeDictionaries.Count} themes, source {d.Source})")) + ")");

    static object? Find(ResourceDictionary dictionary, string key)
    {
        if (dictionary.ContainsKey(key)) return dictionary[key];
        var theme = Application.Current.RequestedTheme == ApplicationTheme.Dark ? "Dark" : "Light";
        foreach (var name in new[] { theme, "Default" })
        {
            if (dictionary.ThemeDictionaries.ContainsKey(name) && dictionary.ThemeDictionaries[name] is ResourceDictionary themed && Find(themed, key) is { } found)
                return found;
        }
        foreach (var merged in dictionary.MergedDictionaries)
        {
            if (Find(merged, key) is { } found) return found;
        }
        return null;
    }
}

/// Lets the user pick which adb to use; saves immediately. Also shows adb's status and can restart
/// its server, e.g. when it stopped seeing phones.
sealed class AdbPicker : StackPanel
{
    static readonly Dictionary<string, string> Names = new() { ["studio"] = "Android Studio", ["system"] = "System", ["bundled"] = "Bundled with scrcpy" };
    readonly AppModel model = AppModel.Shared;
    readonly RadioButtons choices = new();
    readonly List<string> values = [];
    readonly TextBlock status = Dialogs.Note("Checking…");
    readonly Button restart = new() { Content = "Restart adb" };

    public AdbPicker()
    {
        Spacing = 8;
        Children.Add(choices);
        var other = new HyperlinkButton { Content = "Choose another adb…" };
        other.Click += async (_, _) => { if (await Dialogs.PickExe() is { } file) { Set(file); Render(); } };
        Children.Add(other);
        choices.SelectionChanged += (_, _) =>
        {
            if (choices.SelectedIndex >= 0 && values[choices.SelectedIndex] != model.Config.adb) Set(values[choices.SelectedIndex]);
        };
        Children.Add(status);
        ToolTipService.SetToolTip(restart, "Stop and start adb's server, e.g. if phones stopped showing up");
        restart.Click += (_, _) => AskRestart();
        Children.Add(restart);
        Render();
    }

    /// Restarting adb drops every scrcpy connection, so ask first when windows are open. Settings is
    /// already a dialog and WinUI shows one at a time, so the question is a flyout on the button.
    void AskRestart()
    {
        var open = model.Core.OpenWindows();
        if (open == 0) { _ = Restart(); return; }
        var flyout = new Flyout();
        var confirm = new Button { Content = "Restart", Style = Dialogs.Resource<Style>("AccentButtonStyle") };
        confirm.Click += (_, _) => { flyout.Hide(); _ = Restart(); };
        var panel = new StackPanel { Spacing = 8, MaxWidth = 280 };
        panel.Children.Add(new TextBlock { Text = $"This closes {(open == 1 ? "1 open window" : $"{open} open windows")} (mirrors and apps).", TextWrapping = TextWrapping.Wrap });
        panel.Children.Add(confirm);
        flyout.Content = panel;
        flyout.ShowAt(restart);
    }

    async Task Restart()
    {
        restart.IsEnabled = false;
        status.Text = "Restarting…";
        try
        {
            await Task.Run(model.Core.RestartAdb);
            await model.RefreshDevices();
        }
        catch (Exception e) { status.Text = e.Message; restart.IsEnabled = true; return; }
        restart.IsEnabled = true;
        await CheckStatus();
    }

    async Task CheckStatus()
    {
        status.Text = "Checking…";
        var result = await Task.Run(model.Core.AdbStatus);
        if (result.error is { } error) { status.Text = error; return; }
        var devices = $"{result.devices} device{(result.devices == 1 ? "" : "s")}";
        status.Text = string.Join(" · ", new[] { "Status: running", devices, result.version }.Where(p => p != null));
    }

    void Render()
    {
        var current = model.Config.adb;
        choices.Items.Clear();
        values.Clear();
        Add("auto", "Automatic (recommended)", model.Core.ResolveAdb("auto"));
        foreach (var candidate in model.Core.AdbCandidates())
            Add(candidate.source, Names.GetValueOrDefault(candidate.source, candidate.source), candidate.path);
        if (!values.Contains(current)) Add(current, "Custom", current);
        choices.SelectedIndex = values.IndexOf(current);
        _ = CheckStatus();
    }

    void Add(string value, string title, string? path)
    {
        values.Add(value);
        var item = new StackPanel { Spacing = 1 };
        item.Children.Add(new TextBlock { Text = title });
        item.Children.Add(Dialogs.Note(path ?? "Not found"));
        choices.Items.Add(item);
    }

    void Set(string choice) { model.Save(model.Config with { adb = choice }); _ = CheckStatus(); }
}
