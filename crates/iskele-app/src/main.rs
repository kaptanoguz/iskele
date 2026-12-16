//! Main binary entrypoint for **İskele**.

use iskele_core::config::{default_config_path, load_config};
use iskele_ui::LaunchMode;
use std::process::ExitCode;
use tracing_subscriber::EnvFilter;

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let mut args = std::env::args().skip(1);
    let mut mode = LaunchMode::Dock;

    if let Some(flag) = args.next() {
        match flag.as_str() {
            "--version" | "-V" => {
                println!("iskele {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "--help" | "-h" => {
                println!(
                    "iskele {}\n\nUSAGE:\n  iskele [OPTIONS]\n\nOPTIONS:\n  --settings               Open the standalone settings window\n  --restore-cinnamon-panel Restore Cinnamon's native panel and exit\n  -V, --version            Print version\n  -h, --help               Print help",
                    env!("CARGO_PKG_VERSION")
                );
                return ExitCode::SUCCESS;
            }
            "--settings" => {
                mode = LaunchMode::SettingsOnly;
            }
            "--restore-cinnamon-panel" => {
                if let Err(err) = iskele_x11::restore_cinnamon_panel() {
                    eprintln!("failed to restore Cinnamon panel: {err}");
                    return ExitCode::FAILURE;
                }
                println!("Cinnamon panel restored.");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("unknown argument: {other}");
                return ExitCode::from(2);
            }
        }
    }

    let cfg_path = default_config_path();
    let config = match load_config(&cfg_path) {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!("failed to load config at {}: {err}", cfg_path.display());
            return ExitCode::FAILURE;
        }
    };

    match iskele_ui::run_dock_app(&config, mode) {
        Ok(0) => ExitCode::SUCCESS,
        Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        Err(err) => {
            eprintln!("iskele exited with error: {err}");
            ExitCode::FAILURE
        }
    }
}
