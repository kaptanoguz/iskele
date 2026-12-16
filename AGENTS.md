# Agent Guidelines for `iskele`

Read [WORKSPLIT.md](WORKSPLIT.md) before opening a branch or PR.

## Hard Constraints

- **Target platform:** Cinnamon 6.x on X11 (`DISPLAY=:0`), Ubuntu 24.04 / Linux Mint 22 baseline (**GTK 4.14**).
- **Non-AI scope:** This project implements the full non-AI desktop dock and widget package. Do not add AI/LLM quota providers.
- **Contract stability:** `crates/iskele-core` defines the shared types and traits (`IskeleConfig`, `WindowTracker`, `DockShell`, `DesktopRepository`, `IconResolver`, `TrashService`, `MagnificationEngine`, `ThemeProvider`, `WidgetProvider`, `WidgetSnapshot`, `WidgetAction`). Implement those traits in your assigned crate instead of changing `iskele-core` unexpectedly.
- **Zero-warning policy:** Every PR must pass:
  1. `cargo fmt --all -- --check`
  2. `cargo clippy --workspace --all-targets -- -D warnings`
  3. `cargo test --workspace`
- **No unsafe without justification:** `unsafe_op_in_unsafe_fn` is denied workspace-wide. Avoid `unsafe` outside `iskele-x11` unless strictly required by FFI, and document every `unsafe` block with a `// SAFETY:` comment.
- **Keep tests deterministic and offline-safe:** Unit tests run in CI without a live X11 server, D-Bus session, or internet access. Mock/abstract external I/O in unit tests and put integration tests behind appropriate guards if needed.
