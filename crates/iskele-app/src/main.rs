//! Main binary entrypoint for **İskele**.

use iskele_core::config::{default_config_path, load_config};
use iskele_ui::LaunchMode;
use iskele_x11::CinnamonPanelGuard;
use std::process::ExitCode;
use tracing::warn;
use tracing_subscriber::EnvFilter;

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let mut args = std::env::args().skip(1);
    let mut mode = LaunchMode::Dock;
    let mut smoke_test_ms: Option<u64> = None;

    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--version" | "-V" => {
                println!("iskele {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "--help" | "-h" => {
                println!(
                    "iskele {}\n\nUSAGE:\n  iskele [OPTIONS]\n\nOPTIONS:\n  --setup                  Open the first-launch setup wizard\n  --settings               Open the standalone settings window\n  --restore-cinnamon-panel Restore Cinnamon's native panel and exit\n  --smoke-test-ms <MS>     Run live UI briefly and exit cleanly after <MS> ms\n  -V, --version            Print version\n  -h, --help               Print help",
                    env!("CARGO_PKG_VERSION")
                );
                return ExitCode::SUCCESS;
            }
            "--setup" => {
                mode = LaunchMode::SetupWizard;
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
            "--smoke-test-ms" => {
                let Some(raw_ms) = args.next() else {
                    eprintln!("--smoke-test-ms requires a millisecond argument");
                    return ExitCode::from(2);
                };
                match raw_ms.parse::<u64>() {
                    Ok(ms) => smoke_test_ms = Some(ms),
                    Err(err) => {
                        eprintln!("invalid --smoke-test-ms value '{raw_ms}': {err}");
                        return ExitCode::from(2);
                    }
                }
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

    // Show first-launch setup wizard automatically when no config exists yet or onboarding wasn't finished.
    if mode == LaunchMode::Dock
        && smoke_test_ms.is_none()
        && (!cfg_path.exists() || !config.onboarding_completed)
    {
        mode = LaunchMode::SetupWizard;
    }

    // Recover any leftover Cinnamon panel state on startup if previous run crashed.
    if mode == LaunchMode::Dock
        && config.cinnamon.restore_panel_on_exit
        && let Err(err) = iskele_x11::restore_cinnamon_panel()
    {
        warn!("failed to restore stale Cinnamon panel backup: {err}");
    }

    let _panel_guard = if mode == LaunchMode::Dock && config.cinnamon.auto_hide_cinnamon_panel {
        match CinnamonPanelGuard::activate_for_position(
            config.position,
            config.cinnamon.restore_panel_on_exit,
        ) {
            Ok(guard) => Some(guard),
            Err(err) => {
                warn!("failed to auto-hide Cinnamon panel: {err}");
                None
            }
        }
    } else {
        None
    };

    match iskele_ui::run_dock_app(&config, mode, smoke_test_ms) {
        Ok(0) => ExitCode::SUCCESS,
        Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        Err(err) => {
            eprintln!("iskele exited with error: {err}");
            ExitCode::FAILURE
        }
    }
}
