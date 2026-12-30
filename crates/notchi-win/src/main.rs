#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

//! `notchi-win` desktop island executable (Win32 overlay on Windows, `--headless` on Linux/Windows).

mod cli;
mod config;
mod daemon;
#[cfg(windows)]
mod platform;
mod runtime;
mod server;
mod sqlite_loader;

fn main() {
    #[cfg(windows)]
    platform::dll::harden_dll_search_order();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = cli::run(args);
    if code != 0 {
        std::process::exit(code);
    }
}
