# Rosnička

A Windows weather dashboard and local SQLite archive for a GoGEN ME 7900 with an
HP2560AE console. Built with Rust and egui. Czech is the default language.
Choose **Nastavení → English → Save and apply** to switch.
In **Settings → General**, choose **System**, **Dark** or **Light** for the
theme. New databases follow the system by default. Existing databases keep
their saved light or dark appearance.

**First draft.** The app runs with synthetic observations. Station uploads,
cloud history and the SD reader still need validation against a physical console
and a real backup. There is no published installer until the first release.

![Czech Rosnička dashboard showing synthetic observations](assets/preview.png)

## Try it

With Rust installed, run `cargo run --locked -- --preview` for an isolated, temporary
sample archive, or `cargo run --locked` for your own data. **Overview** groups
the latest readings by type and shows outdoor and indoor values side by side.
Click a value to open its chart in **History**,
then choose a time range or enter a date. Each chart shows one
series from the local database. Station uploads, SD imports and Ecowitt recovery
all update that archive. Hover for timestamps and values. CSV exports include
the original source and recording interval for each chart point. Over long
ranges, charts and exports keep the highs and lows while showing fewer points.

On Windows, optional **Close to tray** keeps collection running after the window
closes. Double-click the tray icon to restore the window. Choose **Exit** to stop.
**Start at Windows sign-in** runs as your user, in the background if the tray is
enabled. No service is installed. A sleeping or powered-off PC cannot collect LAN data.

## Forecast, radar and satellite

Open **Forecast → Location** to select [Open-Meteo](https://open-meteo.com/en/docs),
[MET Norway](https://api.met.no/weatherapi/locationforecast/2.0/documentation) or
[ČHMÚ ALADIN](https://www.chmi.cz/predpoved-pocasi/meteogramy-aladin/meteogram-pro-bod-na-mape).
Search for a town or enter decimal coordinates. The database remembers the location
and provider. Place searches use [Open-Meteo and GeoNames](https://open-meteo.com/en/docs/geocoding-api).
Only the selected forecast service receives the coordinates when you view the forecast.
All displayed times and forecast dates use `Europe/Prague`, including for
locations outside Czechia. Summer and winter time switch automatically.

Select a date for hourly values. Open-Meteo and MET Norway show up to 48 hours
and report precipitation for the hour beginning at the listed time. Within its
regional coverage, ALADIN shows the remaining hours of the 72-hour model run
and reports the precipitation rate in mm/h. Temperature ranges cover the displayed
hours. Wind speeds are in km/h. Forecasts refresh hourly while open. Data is
attributed to the selected provider under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).

**Forecast → ALADIN maps** displays [ČHMÚ’s regional forecast maps](https://produkty.chmi.cz/aladin/)
without requiring a location or changing your forecast provider. Choose a layer
and a model run, then drag the slider, step through frames or press **Play**.
The timeline shows the forecast time in Prague and the hours
since the run started. For precipitation, the time marks the end of the 3-hour
or 24-hour total. Only published frames appear. The app checks ČHMÚ’s map list
every 30 minutes while open and loads images on demand.

**Radar** shows [ČHMÚ radar reflectivity](https://produkty.chmi.cz/radar/).
**Satellite** shows [ČHMÚ and EUMETSAT infrared images](https://produkty.chmi.cz/druzice/).
Both show the Czech Republic with playback of the past hour. The controls show
Prague time. Times printed inside the source images can be in UTC.
The location marker is drawn locally.
These views refresh while open, every five minutes for radar and ten for satellite.

Forecasts and images stay in memory and are separate from station readings.
Preview mode uses a synthetic forecast and leaves live imagery offline.

## Connect your station

1. In **Settings**, enable the local receiver. Optionally restrict it to the
   station's IPv4 address. Save and check the receiver status. Allow incoming
   connections only on your trusted private network.
2. On the console, choose **Weather Services → Customized → Ecowitt**. Enter
   the **PC's** LAN IPv4 address, port `8080` (or your configured port) and path
   `/data/report/`. Choose a supported interval. A DHCP reservation helps keep
   the address stable. Check **Settings → Database** for the last local reading.
3. For automatic recovery, keep the normal Ecowitt upload enabled. Get an
   Application Key and API Key from the [Ecowitt Private Center](https://www.ecowitt.net/).
   Enter them with the station MAC in Settings. Enable recovery and save.
   [Ecowitt API documentation](https://doc.ecowitt.net/).
4. For SD backups, select CSV files in **Settings → Database**, review dates
   and ignored columns, then confirm. Local times are interpreted in Prague.
   The reader skips ambiguous or nonexistent local times during clock changes.
   UTC timestamps and explicit offsets still identify the original instant.
   The reader recognises common English headers and metric and imperial unit labels.

An SD file can contain different recording intervals. Rosnička keeps the
original timestamps and estimates the spacing near each row. A single
isolated observation is still useful. There is no interval to configure.

The local HTTP receiver starts disabled. It accepts private IPv4 and loopback
sources on all IPv4 interfaces. The optional IP filter is not authentication.
Do not forward its port to the internet. Cloud recovery uses outbound HTTPS.
Windows stores API credentials in Credential Manager. For development, set
`ECOWITT_APPLICATION_KEY` and `ECOWITT_API_KEY` in the environment. Non-Windows
builds keep keys in memory only. Do not share the database or backups.

## Database

- Local data has the finest expected detail. Preserve overlapping sources and
  select the finer readings per metric. At equal resolution prefer LAN, SD, cloud.
  When comparing SD and five-minute cloud data, charts allow up to 30 seconds
  of SD timing drift. Stored timestamps and intervals stay unchanged.
- **Settings → Database → Database health** shows the first and last reading,
  the last Ecowitt recovery that added data and gaps in the past 730 days.
  Select the gap summary to see dates and affected measurements. Overlapping
  outages count once. The duration spans the readings bounding each gap.
- A gap exceeds 5 minutes 30 seconds for an observed measurement. Allow 15
  minutes for uploads. Checks skip battery indicators and derived values such
  as apparent temperature. Once LAN or SD readings are available, extra fields
  supplied only by Ecowitt stay visible without creating new gaps. A channel
  that falls more than a day behind the others appears separately. Its older
  gaps still count.
- With recovery enabled, Rosnička checks at startup, hourly, after waking
  and when uploads resume after an interruption. It checks for history before
  each active measurement's first reading and groups gaps within half an hour
  into requests, newest first. The lookback defaults to 90 days and is limited
  to 730. If a response contains only unrelated timestamps, Rosnička defers
  that request for six hours and continues with the other gaps.
  Empty or partial responses can be retried in batches after six hours.
  A successful check covering data at least 48 hours old stops automatic retries.
  **Retry unresolved gaps** overrides the wait for missing ranges.
- Ecowitt provides five-minute history for 90 days, then half-hourly through
  365 days and four-hourly through 730 days. Coarse results still leave room
  for SD recovery. Charts connect regularly spaced observations at their
  recorded interval. This does not change the 5 min 30 s completeness test.
  Older gaps leave the list automatically. SD imports can still improve
  readings of any age.
- Missing observations can only be restored at the available resolution. SD
  records can improve cloud history. Keep original backups. Reimporting the
  same data does not duplicate readings.
- The database and chart CSVs keep UTC timestamps. **Go to day** selects a
  Prague calendar day, including all 23 or 25 hours when the clocks change.
  **24 h** always covers 24 elapsed hours.
- Measurements use metric units. Dew point and
  outdoor vapour pressure deficit are estimated from local temperature and humidity
  when absent. Other readings depend on the fields sent by the station or Ecowitt.
- Full resolution is retained by default. **Settings → Database → Compact older readings**
  accepts an inclusive Prague date older than 365 days. Each five-minute period
  keeps the last reading per measurement and source, or the peak wind gust.
  Extra real readings preserve continuity within 330 seconds and the edges of
  existing gaps. Back up first. SQLite reuses freed space.
- The default Windows file is `%LOCALAPPDATA%\Rosnicka\data\rosnicka.data`.
  **Settings → Database → Choose folder** opens that folder’s `rosnicka.data`
  with its saved collection settings. If the file is absent, Rosnička creates
  an empty database with default settings. Choose only folders you trust.
- **Back up** writes `rosnicka.data` to another folder without overwriting an
  existing file. To continue working from that copy, choose its folder.
  The original stays in place. Keep one station per database.
- Keep the working database on a local disk. Use **Back up** for a consistent
  copy and keep a separate copy on another drive. Never move or delete the
  `-wal`, `-shm` or `-journal` files yourself. After a crash, reopen the same
  folder so SQLite can recover committed writes. An unfinished import or
  cleanup rolls back as a unit. You can repeat it after reopening.
- Rosnička remembers the selection in `database.json` in the default data
  directory. If the file or drive is missing at startup, choose a folder
  explicitly or quit and reconnect the drive.
- On upgrade, Rosnička copies the active `weather.sqlite3` or custom file to
  `rosnicka.data` in the same folder and leaves the original as a snapshot.
  Allow space for both files. To open an older standalone SQLite backup,
  place a copy named `rosnicka.data` in a separate folder and choose it.
- Each numeric measurement has a stable key and a stored definition. If an
  update retires a measurement, its existing data remains under **History**
  marked **archived**, with the original unit and CSV export.

If preferences are damaged, Rosnička opens the archive with the settings it
can recover and defaults for missing or invalid values. Review **Settings**
before saving. Check the receiver and cloud recovery in particular. A damaged
network filter disables the receiver. If the saved forecast provider is
unavailable, select another one in **Forecast** to resume location forecasts.

## Windows x64 installation

After the first [release](https://github.com/vojtech-homola/rosnicka/releases),
close Rosnička and use a normal PowerShell session with OpenSSH Client installed.

```powershell
irm https://raw.githubusercontent.com/vojtech-homola/rosnicka/main/install.ps1 | iex
```

The installer verifies the OpenSSH signature and archive checksum, installs
`%USERPROFILE%\.local\bin\rosnicka.exe` and creates a Start menu shortcut.
Settings and history live separately.

## Updates

On Windows x64, open **Settings → Updates → Check for updates**. To check
GitHub every 24 hours while Rosnička is running, enable automatic checks
and choose **Save and apply**. Checks are off by default. When an update is
available, a dot appears beside Settings. Review the release notes, choose
**Download update**, then **Install and restart** when ready.

You can also run `rosnickaupdate` or `rosnicka update` from a terminal with
`%USERPROFILE%\.local\bin` on your PATH. This downloads and verifies the
latest newer stable release, asks the running app to quit and restarts it.
Save or revert edits and finish any database work first.

Both methods verify the OpenSSH signature using Rosnička’s embedded public
key and check the ZIP checksum. The installed app starts a helper copied from the verified
new executable. The helper restores the previous executable if startup fails.
The database and settings remain on disk, including any committed changes.
Preview mode never checks for updates.

## Development and releases

Use the toolchain in [rust-toolchain.toml](rust-toolchain.toml). macOS and Linux
are development targets only. Linux needs a graphical desktop, a C compiler,
pkg-config and OpenSSL development headers. The updater test uses OpenSSH
`ssh-keygen` to sign a synthetic manifest with a disposable key. See
[AGENTS.md](AGENTS.md) for checks and [Backward compatibility](COMPATIBILITY.md)
for changes that affect existing installations and archives.

In VS Code, install the recommended CodeLLDB extension and press **F5** to debug
**Rosnička (preview)** with temporary sample data. To use your own data, select
**Rosnička (local archive)** in **Run and Debug**.

Windows CI runs formatting, Clippy, tests, compilation and a shortcut check.
It checks the installer with PowerShell 7 and Windows PowerShell 5.1 and tests
rejection of modified checksums and archives with PowerShell 7.
Dispatch **Release** manually to build a ZIP and test the installer with a disposable
signing key. To publish, merge the version change on main and push the matching
numeric tag (for example `0.1.0`). The protected release environment supplies
`ROSNICKA_RELEASE_KEY` for signing. Keep an encrypted backup of the private
key outside the repository. Before rotating the release key, plan how installed
versions will verify the transition. They trust the key embedded at build time.
Releases contain the x64 ZIP, SHA256SUMS and its OpenSSH signature.

[MIT license](LICENSE)
