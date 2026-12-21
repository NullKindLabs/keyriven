use std::io;
use std::process::Command;

#[cfg(unix)]
mod unix {
    use std::os::raw::c_int;

    extern "C" {
        fn setpgid(pid: c_int, pgid: c_int) -> c_int;
        fn kill(pid: c_int, sig: c_int) -> c_int;
    }

    const SIGKILL: c_int = 9;

    pub fn set_own_process_group() -> std::io::Result<()> {
        // SAFETY: setpgid only affects the calling child process before exec
        // and does not touch shared memory.
        let rc = unsafe { setpgid(0, 0) };
        if rc == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }

    pub fn kill_process_group(pid: u32) -> bool {
        let Ok(pid) = c_int::try_from(pid) else {
            return false;
        };
        if pid <= 0 {
            return false;
        }
        // SAFETY: kill is called with a negative pid representing the process
        // group created by set_own_process_group.
        let rc = unsafe { kill(-pid, SIGKILL) };
        rc == 0
    }
}

#[cfg(not(unix))]
mod unix {
    use std::io;

    // Only `detach_process_group` on Unix calls this; kept for symmetry with
    // the Unix implementation so the portable lib builds warning-free.
    #[allow(dead_code)]
    pub fn set_own_process_group() -> io::Result<()> {
        Ok(())
    }

    pub fn kill_process_group(_pid: u32) -> bool {
        false
    }
}

/// Put the child in its own process group so timeouts can terminate it and
/// any descendants it spawned.
#[cfg(unix)]
pub fn detach_process_group(cmd: &mut Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: the closure only invokes async-signal-safe libc calls.
    unsafe {
        cmd.pre_exec(unix::set_own_process_group);
    }
}

#[cfg(not(unix))]
pub fn detach_process_group(_cmd: &mut Command) {}

/// Kill the child's entire process group. Returns true when the signal was
/// delivered to a live group.
pub fn kill_process_group(pid: u32) -> bool {
    unix::kill_process_group(pid)
}

/// Kill a child and its process group, then reap it.
pub fn terminate_child(child: &mut std::process::Child) {
    let _ = kill_process_group(child.id());
    let _ = child.kill();
    let _ = child.wait();
}

/// Helper used by tests and callers that need a short, readable IO error.
pub fn io_error(context: &str, err: io::Error) -> String {
    format!("{context}: {err}")
}
