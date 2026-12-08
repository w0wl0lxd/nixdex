//! Shared CLI logic for the `nixdex`, `nix-index`, and `nix-locate` binaries.

use std::io::IsTerminal as _;
use std::sync::OnceLock;

use tracing_subscriber::EnvFilter;

pub mod daemon_client;
pub mod index;
pub mod locate;
pub mod tui;

/// Install `color-eyre` and initialize `tracing-subscriber` writing to stderr.
///
/// Safe to call from every CLI entrypoint (`nixdex`, `nix-index`, `nix-locate`)
/// and from `index::run`/`locate::run` when dispatched through `nixdex`: any
/// duplicate install is ignored cleanly. Respects `RUST_LOG` and defaults to
/// `default_directive` (e.g. `"warn"`) when `RUST_LOG` is unset.
pub fn init_telemetry(default_directive: &str) {
    let _ = color_eyre::install();
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_directive));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal())
        .try_init();
}

/// Default index directory, as the string clap needs for `default_value`.
///
/// Every `--db` argument in this crate shares it, so the default cannot drift
/// between `nixdex`, `nixdex locate` and `nixdex tui`. The value is computed
/// once and leaked into a `OnceLock` because clap wants a `&'static str`.
///
/// A path that is not valid UTF-8 falls back to `/tmp/nixdex`: clap cannot take
/// a non-UTF-8 default, and `NIX_INDEX_DATABASE` overrides it either way.
pub fn default_db_dir() -> &'static str {
    static CACHE: OnceLock<String> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            nixdex_core::nixdex_dir()
                .into_os_string()
                .into_string()
                .unwrap_or_else(|_| String::from("/tmp/nixdex"))
        })
        .as_str()
}
