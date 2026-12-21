using System.Windows;

namespace Keyriven.App;

public partial class App : Application
{
    private SingleInstance? _singleInstance;

    protected override void OnStartup(StartupEventArgs e)
    {
        base.OnStartup(e);

        if (SmokeChecks.TryRun(e.Args, out var smokeExitCode))
        {
            Shutdown(smokeExitCode);
            return;
        }

        _singleInstance = new SingleInstance();
        if (!_singleInstance.TryAcquire())
        {
            SingleInstance.SignalExisting();
            Shutdown(0);
            return;
        }

        MainWindow window;
        try
        {
            window = new MainWindow();
        }
        catch (Exception ex)
        {
            MessageBox.Show(
                "Keyriven could not start: " + ex.Message,
                "Keyriven",
                MessageBoxButton.OK,
                MessageBoxImage.Error);
            Shutdown(1);
            return;
        }

        MainWindow = window;
        _singleInstance.Listen(() => Dispatcher.BeginInvoke(new Action(window.ToggleLauncher)));
        window.ShowLauncher();
    }

    protected override void OnExit(ExitEventArgs e)
    {
        _singleInstance?.Dispose();
        _singleInstance = null;
        base.OnExit(e);
    }
}
