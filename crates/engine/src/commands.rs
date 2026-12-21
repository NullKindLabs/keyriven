//! Explicit, confirmed shell command execution with bounded time and output.
//! Only `run` of a previously issued opaque confirmation token reaches here.

use crate::config::ShellConfig;
use crate::process;
use crate::util::{force_truncate_output, truncate_output};
use std::io::Read;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const POLL_INTERVAL: Duration = Duration::from_millis(5);

#[derive(Debug)]
pub struct ShellResult {
    pub output: String,
    pub truncated: bool,
}

#[derive(Debug)]
pub enum ShellError {
    Disabled,
    EmptyCommand,
    TooLong,
    Timeout { timeout_ms: u64 },
    Spawn(String),
    Failed { status: String, detail: String },
    Io(String),
}

impl std::fmt::Display for ShellError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ShellError::Disabled => write!(f, "Shell commands are disabled in configuration"),
            ShellError::EmptyCommand => write!(f, "Shell command is empty"),
            ShellError::TooLong => write!(f, "Shell command is too long"),
            ShellError::Timeout { timeout_ms } => {
                write!(f, "Shell command timed out after {timeout_ms} ms")
            }
            ShellError::Spawn(message) => write!(f, "Could not start shell: {message}"),
            ShellError::Failed { status, detail } => {
                if detail.is_empty() {
                    write!(f, "Shell command failed ({status})")
                } else {
                    write!(f, "Shell command failed ({status}): {detail}")
                }
            }
            ShellError::Io(message) => write!(f, "Shell command I/O error: {message}"),
        }
    }
}

fn drain_bounded<R: Read>(mut reader: R, limit: usize) -> (Vec<u8>, bool) {
    let mut kept: Vec<u8> = Vec::new();
    let mut truncated = false;
    let mut buffer = [0u8; 8192];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                if kept.len() < limit {
                    let room = limit - kept.len();
                    let take = room.min(count);
                    kept.extend_from_slice(&buffer[..take]);
                    if take < count {
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    (kept, truncated)
}

fn combine_output(
    stdout: &[u8],
    stderr: &[u8],
    max_bytes: usize,
    raw_truncated: bool,
) -> (String, bool) {
    let stdout_text = String::from_utf8_lossy(stdout).into_owned();
    let stderr_text = String::from_utf8_lossy(stderr).into_owned();
    let mut combined = stdout_text;
    if !stderr_text.is_empty() {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&stderr_text);
    }
    let trimmed = combined.trim_end_matches(['\n', '\r']).to_owned();
    let truncated = raw_truncated || trimmed.len() > max_bytes;
    let final_text = if raw_truncated || trimmed.len() > max_bytes {
        if raw_truncated {
            force_truncate_output(&trimmed, max_bytes)
        } else {
            truncate_output(&trimmed, max_bytes)
        }
    } else {
        trimmed
    };
    (final_text, truncated)
}

/// Execute `command` with the configured shell (`<program> -c <command>`),
/// bounded output capture and a hard process-group timeout. This function is
/// only called after explicit confirmation.
pub fn run_shell(command: &str, config: &ShellConfig) -> Result<ShellResult, ShellError> {
    if !config.enabled {
        return Err(ShellError::Disabled);
    }
    let command = command.trim();
    if command.is_empty() {
        return Err(ShellError::EmptyCommand);
    }
    if command.len() > config.max_command_bytes {
        return Err(ShellError::TooLong);
    }
    if command.contains('\0') {
        return Err(ShellError::Spawn("command contains NUL".to_owned()));
    }

    let mut cmd = Command::new(&config.program);
    cmd.arg("-c")
        .arg(command)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    process::detach_process_group(&mut cmd);

    let mut child = cmd
        .spawn()
        .map_err(|err| ShellError::Spawn(err.kind().to_string()))?;
    let pid = child.id();
    let stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            process::terminate_child(&mut child);
            return Err(ShellError::Io("missing stdout pipe".to_owned()));
        }
    };
    let stderr = match child.stderr.take() {
        Some(stderr) => stderr,
        None => {
            process::terminate_child(&mut child);
            return Err(ShellError::Io("missing stderr pipe".to_owned()));
        }
    };

    let limit = config.max_output_bytes;
    let stdout_handle = thread::spawn(move || drain_bounded(stdout, limit));
    let stderr_handle = thread::spawn(move || drain_bounded(stderr, limit));

    let timeout = Duration::from_millis(config.timeout_ms);
    let started = Instant::now();
    let mut timed_out = false;
    let mut status = None;

    loop {
        match child.try_wait() {
            Ok(Some(exit)) => {
                status = Some(exit);
                break;
            }
            Ok(None) => {
                if started.elapsed() >= timeout {
                    timed_out = true;
                    break;
                }
                thread::sleep(POLL_INTERVAL);
            }
            Err(err) => {
                process::terminate_child(&mut child);
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return Err(ShellError::Io(err.kind().to_string()));
            }
        }
    }

    // Kill the whole process group so descendants cannot keep pipes open or
    // outlive a timed-out command. On normal exit this is usually a no-op.
    process::kill_process_group(pid);
    let final_status = if let Some(exit) = status {
        exit
    } else {
        let _ = child.kill();
        match child.wait() {
            Ok(exit) => exit,
            Err(err) => {
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return Err(ShellError::Io(err.kind().to_string()));
            }
        }
    };
    let stdout_join = stdout_handle.join();
    let stderr_join = stderr_handle.join();

    if timed_out {
        return Err(ShellError::Timeout {
            timeout_ms: config.timeout_ms,
        });
    }
    let (out_bytes, out_truncated) =
        stdout_join.map_err(|_| ShellError::Io("stdout reader panicked".to_owned()))?;
    let (err_bytes, err_truncated) =
        stderr_join.map_err(|_| ShellError::Io("stderr reader panicked".to_owned()))?;
    let (output, truncation_by_limit) = combine_output(
        &out_bytes,
        &err_bytes,
        limit,
        out_truncated || err_truncated,
    );

    if !final_status.success() {
        let status_text = match final_status.code() {
            Some(code) => format!("exit status {code}"),
            None => "terminated by signal".to_owned(),
        };
        let detail = if err_bytes.is_empty() && out_bytes.is_empty() {
            String::new()
        } else {
            let mut error_text = String::new();
            let err_text = String::from_utf8_lossy(&err_bytes[..err_bytes.len().min(400)])
                .trim()
                .to_owned();
            let out_text = String::from_utf8_lossy(&out_bytes[..out_bytes.len().min(400)])
                .trim()
                .to_owned();
            if !err_text.is_empty() {
                error_text.push_str(&err_text);
            }
            if !out_text.is_empty() {
                if !error_text.is_empty() {
                    error_text.push_str(" / ");
                }
                error_text.push_str(&out_text);
            }
            error_text
        };
        return Err(ShellError::Failed {
            status: status_text,
            detail,
        });
    }

    Ok(ShellResult {
        output,
        truncated: truncation_by_limit,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(timeout_ms: u64, max_output_bytes: usize) -> ShellConfig {
        ShellConfig {
            enabled: true,
            program: "/bin/sh".to_owned(),
            timeout_ms,
            max_output_bytes,
            max_command_bytes: 4096,
        }
    }

    #[test]
    fn runs_shell_and_combines_output() {
        let result = run_shell("printf 'hello'", &config(2000, 4096)).unwrap();
        assert_eq!(result.output, "hello");
        assert!(!result.truncated);

        let result = run_shell("printf 'out\\n'; printf 'err' >&2", &config(2000, 4096)).unwrap();
        assert_eq!(result.output, "out\nerr");
    }

    #[test]
    fn captures_nonzero_exit_as_error() {
        let err = run_shell("printf 'bad' >&2; exit 3", &config(2000, 4096)).unwrap_err();
        match err {
            ShellError::Failed { status, detail } => {
                assert!(status.contains('3'));
                assert!(detail.contains("bad"));
            }
            other => panic!("unexpected error: {other}"),
        }
    }

    #[test]
    fn truncates_large_output() {
        let result = run_shell("yes abcdef | head -c 5000", &config(2000, 128)).unwrap();
        assert!(result.truncated, "expected truncation");
        assert!(result.output.len() <= 128);
        assert!(result.output.contains("truncated"));
    }

    #[test]
    fn times_out_and_kills_process_group() {
        let started = Instant::now();
        let err = run_shell("sleep 5", &config(100, 4096)).unwrap_err();
        let elapsed = started.elapsed();
        assert!(matches!(err, ShellError::Timeout { timeout_ms: 100 }));
        assert!(elapsed < Duration::from_secs(2), "elapsed: {elapsed:?}");
    }

    #[test]
    fn background_child_does_not_hold_pipes_open() {
        let started = Instant::now();
        let result = run_shell("sleep 5 & printf done", &config(2000, 4096)).unwrap();
        assert_eq!(result.output, "done");
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn rejects_empty_disabled_and_too_long() {
        let mut cfg = config(1000, 4096);
        assert!(matches!(
            run_shell("  ", &cfg).unwrap_err(),
            ShellError::EmptyCommand
        ));
        cfg.enabled = false;
        assert!(matches!(
            run_shell("echo hi", &cfg).unwrap_err(),
            ShellError::Disabled
        ));
        cfg.enabled = true;
        cfg.max_command_bytes = 3;
        assert!(matches!(
            run_shell("echo hi", &cfg).unwrap_err(),
            ShellError::TooLong
        ));
    }

    #[test]
    fn handles_quotes_without_extra_interpolation() {
        let result = run_shell("printf '%s' 'a b; $(echo nope)'", &config(2000, 4096)).unwrap();
        assert_eq!(result.output, "a b; $(echo nope)");
    }
}
