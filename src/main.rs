#![cfg_attr(all(windows, not(feature = "script")), windows_subsystem = "windows")]

#[cfg(windows)]
mod app;
#[cfg(all(windows, feature = "script"))]
mod script;
#[cfg(windows)]
mod settings;
#[cfg(windows)]
mod text;
#[cfg(windows)]
mod theme;
#[cfg(windows)]
mod ui;
#[cfg(windows)]
mod update;
#[cfg(windows)]
mod win;

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    let mut new_window = false;
    let mut paths = Vec::new();

    for arg in std::env::args_os().skip(1) {
        match arg.to_str() {
            Some("-n" | "--new-window") => new_window = true,
            _ => {
                let path = std::path::PathBuf::from(&arg);
                paths.push(std::path::absolute(&path).unwrap_or(path));
            }
        }
    }

    #[cfg(feature = "script")]
    if let Some(script) = std::env::var_os("KILAT_SCRIPT") {
        return script::run(std::path::Path::new(&script));
    }

    if !new_window && win::hand_over(&paths) {
        return Ok(());
    }

    win::run(settings::Settings::load(), paths)
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Kilat runs on Windows only.");
}
