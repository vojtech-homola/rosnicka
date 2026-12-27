# Rosnička contributor instructions

Rosnička is a personal weather archive for one GoGEN ME 7900 (HP2560AE) station.
The repository is public. Keep work focused on one user with a Windows PC that is
only on part of the day. Prefer straightforward, testable code over infrastructure.

## Product boundaries

- Use Rust 2024 and egui/eframe. Keep the desktop app self-contained with bundled SQLite.
- Develop in English, including code, comments, commits and documentation. Czech is the
  default interface. Keep Czech and English labels together and allow switching in Settings.
- Windows x64 is the only CI, installation and release target. Keep macOS and Linux
  available for local development. Gate tray, Credential Manager and login startup on Windows.
- Keep acquisition independent of the window. Closing to tray and starting at sign-in
  are user options. Never hide the window without a way to restore it.
- LAN Ecowitt POSTs are primary. Use the default Ecowitt cloud API for gap recovery
  and allow SD backup CSV imports. Do not silently add other weather services.

## Data

- Store UTC timestamps, metric values, original source and resolution. Preserve the best
  detail per measurement. Imports must be repeatable and must not double-count rain.
- Retain full detail for at least 365 days. Older readings may be reduced to five minutes.
  Never invent samples to fill a graph. Keep deletions explicit and transactional.
- Never commit personal station identifiers, account details, location, API keys, upload
  passkeys, real CSV files, credentials, database files or raw network captures.
  Never log authenticated URLs. Test with synthetic data or isolated temporary databases.
- Porter's setup is a reference. Keep signing keys and configuration independent.

## Backward compatibility

Most layout, navigation and in-memory display changes can evolve freely. Check
[COMPATIBILITY.md](COMPATIBILITY.md) when touching saved data or its meaning,
station and file formats, Windows integration, or the update process. Some
English labels also serve as SD column aliases or exported CSV values.

For affected changes, explain what happens to existing installations, including
skipped releases and failed startup. Keep old synthetic examples and add a test
for any migration. The updater can restore the executable only.

## Verification

Run the following from the root with the pinned Rust toolchain.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked
cargo run --locked -- --preview
```

For egui inspection, set EGUI_INSPECTION=127.0.0.1:5719 and run
`cargo run --locked --features inspection -- --preview`. Inspect the live widgets
and rendered frame in both languages. Only use loopback for inspection.
Never point automated tests at the owner's real station.

Use pull requests into main. CI must pass before squash merge. Release workflow
dispatch is a dry run. Only publish by pushing a numeric tag matching Cargo.toml
when explicitly asked to release.
