use keyriven_core::config::RuntimePaths;
use keyriven_core::engine::{serve, Engine};
use keyriven_core::util::truncate_text;
use keyriven_core::windows::{
    linux_default_settings_path, run_one_shot_action, serve_wm_rpc, LinuxBackend,
    WindowManagerSession,
};
use std::io::{self, Write};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--wm-rpc") {
        let mut session = WindowManagerSession::new(Some(linux_default_settings_path()));
        let backend = LinuxBackend::detect(None);
        let stdin = io::stdin();
        let stdout = io::stdout();
        let mut reader = stdin.lock();
        let mut writer = stdout.lock();
        if let Err(err) = serve_wm_rpc(&mut session, &backend, &mut reader, &mut writer) {
            if err.kind() != io::ErrorKind::BrokenPipe {
                let _ = writeln!(
                    io::stderr(),
                    "keyriven-engine: wm-rpc I/O error: {}",
                    err.kind()
                );
                std::process::exit(1);
            }
        }
        return;
    }
    if args.first().map(String::as_str) == Some("--wm-action") {
        let Some(action) = args.get(1) else {
            let _ = writeln!(
                io::stderr(),
                "usage: keyriven-engine --wm-action <action> [--window-id <id>]"
            );
            std::process::exit(2);
        };
        let window_id = args
            .windows(2)
            .find(|pair| pair[0] == "--window-id")
            .map(|pair| pair[1].as_str());
        match run_one_shot_action(action, window_id) {
            Ok(val) => {
                let _ = writeln!(io::stdout(), "{val}");
                return;
            }
            Err(error) => {
                let val = serde_json::json!({"ok": false, "error": error});
                let _ = writeln!(io::stdout(), "{val}");
                std::process::exit(1);
            }
        }
    }

    let paths = RuntimePaths::from_env();
    let (mut engine, diagnostics) = Engine::bootstrap(&paths);
    for diagnostic in diagnostics {
        eprintln!("keyriven-engine: {}", truncate_text(&diagnostic, 300));
    }

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();
    if let Err(err) = serve(&mut engine, &mut reader, &mut writer) {
        if err.kind() != io::ErrorKind::BrokenPipe {
            let _ = writeln!(io::stderr(), "keyriven-engine: I/O error: {}", err.kind());
            std::process::exit(1);
        }
    }
}
