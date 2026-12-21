use keyriven_core::config::RuntimePaths;
use keyriven_core::engine::{serve, Engine};
use keyriven_core::util::truncate_text;
use std::io::{self, Write};

fn main() {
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
