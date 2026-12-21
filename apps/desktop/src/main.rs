//! Thin entry point: all behaviour lives in the library modules.

fn main() -> std::process::ExitCode {
    keyriven::ui::run()
}
