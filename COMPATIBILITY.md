# Backward compatibility

Overview layout, navigation, graph styling, map playback and in-memory caches
can usually change freely. Check the tables below if a change affects something
saved, sent by the station, read by another program or used by an older build.

## Highest risk — history and startup

A PC can skip releases. An old SQLite backup can be opened years later, even
after a fresh install. **The updater restores only the executable if startup
fails.** The new app opens the archive and starts collection before signalling
readiness. A committed migration can therefore outlive a failed update.

| What can break | What to preserve | Where to check |
| --- | --- | --- |
| History appears empty | Preserve the Windows data root `%LOCALAPPDATA%\Rosnicka\data` or `ROSNICKA_DATA_DIR`, the fixed filename `rosnicka.data` and the absolute file path in `database.json`. A missing selected drive must never create a replacement archive. | [Startup](src/main.rs), [database selection](src/storage.rs) |
| Readings disappear | `samples` is keyed by `(key, ts, source)`. Time is UTC Unix seconds. `step` is seconds, with zero for direct readings and SD points with unknown spacing. Source IDs are LAN 0, SD 1 and Ecowitt 2, in priority order at equal resolution. Preserve 365 days of full detail and peak gusts during compaction. | [Queries, writes and compaction](src/db.rs) |
| Graphs silently mix units | The metric definition supplies the unit for every historical value. `tempf` already contains °C and `windspeedmph` contains km/h. Keep counters distinct from rates. Use a new key or migrate explicitly when changing a measurement’s meaning. | [Metrics and LAN conversion](src/weather.rs) |
| Recovery skips gaps | `fetched` records legacy UTC day prefixes. `history_requests` records exact requests. Successful requests can return empty data. Derive coverage from samples. Test overlap and repeat imports without adding rain counters. | [Cloud history](src/cloud.rs), [SD reader](src/sd.rs) |
| Settings silently reset | Keep old names readable when renaming fields. Preserve types and units, including legacy SD interval in minutes and integer coordinates in ten-thousandths of a degree. | [Settings](src/settings.rs), [location](src/forecast.rs) |
| Coordinates go to an unintended service | Preserve provider identifiers independently of UI labels. When a provider is unavailable, wait for an explicit choice before fetching a location forecast. | [Providers](src/forecast.rs), [source selector](src/ui/forecast.rs) |

### Database location

**Choose folder** opens the existing `rosnicka.data` or creates an empty one.
**Back up** writes the same filename in another folder and refuses to replace
an existing file. Both use a temporary file in the destination directory for
new archives. A failed switch keeps the previous selection.

On startup without a selector, prefer the fixed name in the data root, then
look for the original `weather.sqlite3`. An existing selector takes priority.
For a legacy filename, use SQLite backup to include committed writes still in
the write-ahead log. Migrate the copy before publishing it beside the original.
If a selected legacy file and `rosnicka.data` both exist, ask the user to
choose a folder. Never merge histories or overwrite either file.

Keep the selector a JSON string containing the absolute **file** path. This
lets earlier builds with a selector find the new file after an executable
rollback. Builds predating the selector still use `weather.sqlite3`. The two
files can diverge once either app records new readings.

### Interrupted writes

Use SQLite WAL and set `synchronous=FULL` on each archive connection. Each
LAN packet, cloud response with its attempt record, SD import, settings save,
migration and cleanup commits as one transaction. A normal exit drains the
active writes and waits for a backup or folder switch. A crash can discard
an unfinished transaction. Leave the database and journals together. SQLite
recovers on open. When a nonempty log or rollback journal is present, run
`quick_check` before migrating. Surface errors and keep the original file.

Use the SQLite backup API with a read transaction. Checkpoint and check new
files before publishing them without replacement. Never rename a live
database away from its log. CSV export writes a separate temporary file and
only accepts a CSV destination. Durability relies on a local filesystem and
storage that honour flush requests. Keep backups on a separate device.

### Time and SD imports

The UI, forecast date groups and SD local clock readings always use
`Europe/Prague`. The app ignores previous station and location `zone` values
but preserves valid values for rollback. Existing UTC rows and exports keep
their original timestamps. No time conversion runs on startup, even across
skipped releases. An older executable can still use its previous zone after
rollback. Check the preview before repeating a local-time import originally
made with a different zone, since the same clock reading can represent a
different instant.

Preserve UTC source fields, Unix timestamps and explicit offsets. Skip
ambiguous or nonexistent local readings. Valid legacy `interval` settings
survive for rollback. New SD imports infer row spacing from neighbouring
timestamps. Existing rows are untouched on upgrade.

### Recovery and compaction

Startup creates missing `history_requests` and `history_failures` tables within
the schema transaction. Both are independent of the version 0 and 1 tables.
Older executables ignore them and can fetch a range again after rollback. Never mark
a full day in `fetched` for a partial request. Save readings and successful
attempts atomically. Preserve previous checks as retry hints, including empty
responses. A failed response can only postpone a retry. Check cloud age tiers
against the exact UTC instant. Limit new recovery to 730 days.

A cleanup date includes the whole Prague date and must leave at least 365
elapsed days intact. Keep the original timestamps, sources, resolution,
peak gusts and enough intermediate points to maintain the 330-second limit.
A later SD import can restore deleted detail. Old compacted databases may
already have lost intermediate points. Never reconstruct those readings.

### Measurement changes

SQLite `user_version` 0 covers original archives and new files. The transaction
to version 1 adds `metric_definitions` and leaves the original tables readable
by the previous executable. A failed transaction leaves the old version intact.
This build refuses newer schemas before writing. Test both startup and **Choose
folder**, which validates an existing file before initialization.

- **Add a numeric measurement** with a stable key in `METRICS`, its input
  mappings and Overview group. On opening the file the app registers its unit,
  Czech and English labels and precision. No column change or backfill is needed.
- **Retire a measurement** by removing the active definition and input and
  Overview mappings. History reads its stored definition for graphs and CSV.
  Move any original version 0 definition to `RETIRED_V0` so clients skipping
  straight from an unversioned archive can still supply its metadata.
- **Change meaning or storage type** with a new key or a tested migration.
  A conflicting unit for a registered key aborts initialization. Non-numeric
  values would need a separate storage design. Keep the old executable able
  to read and write after a failed startup, or provide a data recovery path.

### Preference changes

`prefs` row 1 stores a flat JSON object. Its `format_version` is independent of
SQLite and the app version. Unversioned settings use the same fields as version
1 and gain a marker on save. Add version conversions before field decoding in
[settings.rs](src/settings.rs). Include new fields in the reader and defaults.

Missing or invalid fields use individual defaults. Unknown fields survive a
save. For newer formats the writer patches only changed fields. A truncated
record can recover complete leading fields while disabling automatic connections.
Opening the archive leaves the damaged record in place. Earlier executables
that predate this reader can still discard unknown fields when saving.

The `theme` field accepts `System`, `Dark` and `Light`. If it is missing or
invalid, read the old `dark` boolean, then fall back to `System`. Continue to
write `dark` for older builds. They show `System` as light. The current app
also uses light if the operating system supplies no preference.

## Interfaces outside the app

| Interface | Compatibility check |
| --- | --- |
| Station and files | Keep the configured port, Ecowitt form POST to `/data/report/`, field aliases and unit conversions. Preserve old [SD headers](src/sd.rs), including aliases derived from English metric labels. [Chart CSV](src/ui.rs) uses `utc,metric,value,unit,source,interval_s` and English source values `Station`, `SD`, `Ecowitt`. Chart exports contain displayed points. Use SQLite backups for restoration. |
| Windows user profile | [Credential Manager](src/cloud.rs) uses service `Rosnicka`, account `Ecowitt`, and the application key followed by a newline and the API key. Credentials live outside the archive. Keep the [Run entry](src/windows.rs) named `Rosnicka`, `--background`, the Start menu shortcut, and the `instance.lock` and `show` files working across updates. |
| Installed updater | An [old client](src/update/mod.rs) reads the latest stable numeric tag directly. Keep the repository, `rosnicka-<version>-windows-x64.zip`, root `rosnicka.exe`, `SHA256SUMS`, `SHA256SUMS.ssh` and `rosnicka-release` signing namespace compatible. Changing [release.pub](assets/release.pub) and [install.ps1](install.ps1) alone leaves old clients unable to verify the new key. Plan for skipped releases. |
| Restart and rollback | The old app runs the **new** [helper](src/update/install.rs) with `--apply-update <version>`. Preserve the staging directory, locks, `helper-ready` → `apply` handoff and startup `ready` acknowledgement. Exercise failure before readiness. The installer uses `--install`. In-app updates replace only the executable, so existing [launchers](scripts/rosnickaupdate.cmd) still need `rosnicka update`. |

External services can change independently. For example, the [ALADIN map
reader](src/aladin.rs) depends on ČHMÚ’s HTML grid. Check provider responses
with synthetic examples when updating an adapter. Keep unavailable forecasts,
radar and satellite images isolated from station collection and history.

## When a change crosses one of these boundaries

1. Identify the oldest affected file, device setting or installed client and
   the visible failure. Keep the previous input as a synthetic test case.
2. Exercise the change through the real reader or updater, including a direct
   upgrade that skips intermediate versions. For storage, save, reopen, check
   historical values and write another reading. Test failure and recovery.
3. Run the [project checks](AGENTS.md). The [archive tests](src/storage/compatibility.rs)
   use the original schema and fixed JSON. Extend them for new formats. Mention
   any required backup, manual action or downgrade limit in the release notes.
