namespace Keyriven.App;

/// <summary>
/// Session-scoped named mutex makes Keyriven single-instance. Later launches
/// signal a named event so the resident palette toggles once and they exit.
/// </summary>
public sealed class SingleInstance : IDisposable
{
    private const string MutexName = @"Local\Keyriven.Ports.SingleInstance";
    private const string ToggleEventName = @"Local\Keyriven.Ports.Toggle";

    private Mutex? _mutex;
    private EventWaitHandle? _toggleEvent;
    private EventWaitHandle? _stopEvent;
    private Thread? _listener;

    public bool IsPrimary { get; private set; }

    public bool TryAcquire()
    {
        _mutex = new Mutex(initiallyOwned: true, MutexName, out var createdNew);
        IsPrimary = createdNew;
        if (!createdNew)
        {
            _mutex.Dispose();
            _mutex = null;
            return false;
        }
        _toggleEvent = new EventWaitHandle(false, EventResetMode.AutoReset, ToggleEventName);
        _stopEvent = new EventWaitHandle(false, EventResetMode.ManualReset);
        return true;
    }

    public static void SignalExisting()
    {
        for (var attempt = 0; attempt < 25; attempt++)
        {
            try
            {
                using var handle = EventWaitHandle.OpenExisting(ToggleEventName);
                handle.Set();
                return;
            }
            catch (WaitHandleCannotBeOpenedException)
            {
                Thread.Sleep(80);
            }
        }
    }

    public void Listen(Action onToggle)
    {
        if (!IsPrimary || _toggleEvent is null || _stopEvent is null)
        {
            return;
        }
        _listener = new Thread(() =>
        {
            var handles = new WaitHandle[] { _toggleEvent, _stopEvent };
            while (true)
            {
                int index;
                try
                {
                    index = WaitHandle.WaitAny(handles);
                }
                catch (Exception)
                {
                    break;
                }
                if (index == 1)
                {
                    break;
                }
                if (index == 0)
                {
                    onToggle();
                }
            }
        })
        {
            IsBackground = true,
            Name = "Keyriven single-instance listener",
        };
        _listener.Start();
    }

    public void Dispose()
    {
        _stopEvent?.Set();
        _listener?.Join(500);
        _toggleEvent?.Dispose();
        _stopEvent?.Dispose();
        _toggleEvent = null;
        _stopEvent = null;
        if (_mutex is not null)
        {
            try
            {
                _mutex.ReleaseMutex();
            }
            catch (ApplicationException)
            {
            }
            _mutex.Dispose();
            _mutex = null;
        }
        IsPrimary = false;
    }
}
