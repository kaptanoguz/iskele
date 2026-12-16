# İskele — Antigravity ↔ Grok Build Work Split

This document defines strict crate ownership and PR boundaries so **Antigravity** and **Grok Build** can develop in parallel with zero merge conflicts.

## Ownership Matrix

| Crate | Owner | Scope | Notes |
| :--- | :--- | :--- | :--- |
| `crates/iskele-core` | **Antigravity** *(schema steward)* | Shared models, config, errors, traits | Do NOT modify in parallel PRs unless an issue explicitly asks for a contract update. |
| `crates/iskele-x11` | **Antigravity** | EWMH, Strut, XShape, XRandR, XComposite/XDamage, Cinnamon panel watchdog | Requires live Cinnamon/X11 session verification. |
| `crates/iskele-ui` | **Antigravity** | GTK4 + `gdk4-x11` dock window, wallpaper blur surface, previews, flyouts, top strip | Requires live Cinnamon/X11 visual verification. |
| `crates/iskele-app` | **Antigravity** | Binary entrypoint, runtime wiring, `.deb` packaging | Integration crate. |
| `crates/iskele-physics` | **Grok Build** | Magnification curve, spring physics, layout & intellihide math | Pure Rust, zero GTK/X11 deps, deterministic unit tests. |
| `crates/iskele-desktop` | **Grok Build** | `.desktop` scanner, `WM_CLASS` matcher, icons, Jump Lists, Trash, Folder Stacks | Freedesktop standards, unit tested with temp dirs. |
| `crates/iskele-widgets` | **Grok Build** | All non-AI widget backends (`clock`, `weather`, `sysinfo`, `media`, `dbus_sys`, `audio_hw`, `screenshot`) | **Strict non-AI rule:** no AI/LLM quota providers. |
| `crates/iskele-theme` | **Grok Build** | 6 built-in themes, tokens, dynamic GTK4 CSS generator, custom theme loader | Pure Rust + snapshot/unit tests. |
| `crates/iskele-settings-ui` | **Grok Build** | Standalone GTK4 settings window bound to `IskeleConfig` | Targets GTK 4.14 (`v4_14`), testable independently. |

## PR Rules

1. **One issue / one logical scope per PR.** Branch naming: `feat/<crate>-<topic>` or `fix/<crate>-<topic>`.
2. **Touch only your owned crate(s).** If you need a new dependency inside a crate you own, add it to that crate's `Cargo.toml` (or coordinate root `Cargo.toml` only when needed).
3. **Target GTK 4.14 (`v4_14`)** — do not enable `v4_16` or newer features on `gtk4` / `gdk4-x11` (Ubuntu 24.04 CI and Linux Mint 22 ship GTK 4.14).
4. **No AI widgets.** Do not add AI quota/API providers.
5. **CI must be green before merge:**
   - `cargo fmt --all -- --check`
   - `cargo clippy --workspace --all-targets -- -D warnings`
   - `cargo test --workspace`
