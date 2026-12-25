# Rosnička

A Windows weather dashboard and local SQLite archive for a GoGEN ME 7900 with an
HP2560AE console. Built with Rust and egui. Czech is the default language.
Choose **Nastavení → English → Save and apply** to switch.

**First draft.** The app runs with synthetic observations. Station uploads,
cloud history and the SD reader still need validation against a physical console
and a real backup. There is no published installer until the first release.

![Czech Rosnička dashboard showing synthetic observations](assets/preview.png)

## Try it

With Rust installed, run `cargo run --locked -- --preview` for an isolated, temporary
sample archive, or `cargo run --locked` for your own data. Click any measurement to
explore its history. Choose a time range or enter a date. Chart colours identify
the data source. Hover for timestamps and values. The CSV export contains chart
points, which may be reduced to preserve extrema over long ranges.

On Windows, optional **Close to tray** keeps collection running after the window
closes. Double-click the tray icon to restore the window. Choose **Exit** to stop.
**Start at Windows sign-in** runs as your user, in the background if the tray is
enabled. No service is installed. A sleeping or powered-off PC cannot collect LAN data.

## Connect your station

1. In **Settings**, enable the local receiver. Optionally restrict it to the
   station's IPv4 address. Save and check the receiver status. Allow incoming
   connections only on your trusted private network.
2. On the console, choose **Weather Services → Customized → Ecowitt**. Enter
   the **PC's** LAN IPv4 address, port `8080` (or your configured port) and path
   `/data/report/`. Choose a supported interval. A DHCP reservation helps keep
   the address stable. Check **Archive** for the last local reading.
3. For automatic recovery, keep the normal Ecowitt upload enabled. Get an
   Application Key and API Key from the [Ecowitt Private Center](https://www.ecowitt.net/).
   Enter them with the station MAC in Settings. Enable recovery and save.
   [Ecowitt API documentation](https://doc.ecowitt.net/).
4. For SD backups, set the station time zone and the console recording interval
   in Settings. The defaults are Europe/Prague and one minute. Select CSV files in
   **Archive**, review dates and ignored columns, then confirm. Prefer timestamped
   exports. Ambiguous local times at clock changes are skipped instead of guessed.
   The reader recognises common English headers and metric and imperial unit labels.

The local HTTP receiver starts disabled. It accepts private IPv4 and loopback
sources on all IPv4 interfaces. The optional IP filter is not authentication.
Do not forward its port to the internet. Cloud recovery uses outbound HTTPS.
Windows stores API credentials in Credential Manager. For development, set
`ECOWITT_APPLICATION_KEY` and `ECOWITT_API_KEY` in the environment. Non-Windows
builds keep keys in memory only. Do not share the database or backups.

## Archive behavior

- Local data has the finest expected detail. Preserve overlapping sources and
  select the finer readings per metric. At equal resolution prefer LAN, SD, cloud.
- Recovery checks for uncovered cloud history windows at startup, hourly, after
  waking and when local reports resume after an interruption. It starts with the
  newest data and leaves a short delay for Ecowitt publication. The default is
  90 days. Set up to 1460 days for older, progressively coarser history. Use
  **Recheck full period** to revisit previously scanned windows.
- Missing observations can only be restored at the available resolution. SD
  records can improve cloud history. Keep original backups. Reimporting the
  same data does not duplicate readings.
- All timestamps are stored in UTC. Measurements use metric units. Dew point and
  outdoor vapour pressure deficit are estimated from local temperature and humidity
  when absent. Other readings depend on the fields sent by the station or Ecowitt.
- Full resolution is retained by default. **Archive → Compact older readings**
  keeps one actual reading per source and metric per five minutes after 365 days,
  preserving peak gusts. Back up first. SQLite reuses freed space.
- The Windows database lives at `%LOCALAPPDATA%\Rosnicka\data\weather.sqlite3`.
  Archive displays the actual path and can make a consistent SQLite backup.
  Use one station per archive.

## Windows x64 installation

After the first [release](https://github.com/vojtech-homola/rosnicka/releases),
close Rosnička and use a normal PowerShell session with OpenSSH Client installed.

```powershell
irm https://raw.githubusercontent.com/vojtech-homola/rosnicka/main/install.ps1 | iex
```

The installer verifies the OpenSSH signature and archive checksum, installs
`%USERPROFILE%\.local\bin\rosnicka.exe` and creates a Start menu shortcut.
Run it again to upgrade. Settings and history live separately.

## Development and releases

Use the toolchain in [rust-toolchain.toml](rust-toolchain.toml). macOS and Linux
are development targets only. Linux needs a graphical desktop, a C compiler,
pkg-config and OpenSSL development headers. See [AGENTS.md](AGENTS.md) for checks.

Windows CI runs formatting, Clippy, tests, compilation and a shortcut check.
It checks the installer with PowerShell 7 and Windows PowerShell 5.1 and tests
rejection of modified checksums and archives with PowerShell 7.
Dispatch **Release** manually to build a ZIP and test the installer with a disposable
signing key. To publish, merge the version change on main and push the matching
numeric tag (for example `0.1.0`). The protected release environment supplies
`ROSNICKA_RELEASE_KEY`. Rotate its Ed25519 key together with the public key in
[assets/release.pub](assets/release.pub) and [install.ps1](install.ps1).
Releases contain the x64 ZIP, SHA256SUMS and its OpenSSH signature.

[MIT license](LICENSE)
