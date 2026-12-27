//! Fixed examples of archived readings and saved preferences.
//! Keep the old SQL and JSON independent of today's constructors and serializers.
use super::*;
use crate::{
    cloud,
    forecast::Provider,
    weather::{CLOUD, LAN, METRICS, SD, Sample},
};
use serde_json::{Value, json};

#[test]
fn original_archive_survives_startup_writes_and_reopening_as_a_backup() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let path = root.join("weather.sqlite3");
    let legacy = json!({
        "lang":"En", "dark":true, "port":8765, "listen":true, "ip":"127.0.0.1",
        "tray":false, "startup":true, "cloud":true, "mac":"02:00:00:00:00:01",
        "days":45, "zone":"UTC", "interval":5
    });
    {
        // Schema from 83d2f8f, populated only with synthetic observations.
        let db = rusqlite::Connection::open(&path)?;
        db.execute_batch(
            "CREATE TABLE prefs(id INTEGER PRIMARY KEY, json TEXT NOT NULL);
             CREATE TABLE samples(
                 key TEXT NOT NULL, ts INTEGER NOT NULL, source INTEGER NOT NULL,
                 step INTEGER NOT NULL, value REAL NOT NULL,
                 PRIMARY KEY(key,ts,source)
             ) WITHOUT ROWID;
             CREATE INDEX last_local ON samples(ts DESC) WHERE source=0;
             CREATE TABLE fetched(
                 station TEXT, day INTEGER, through INTEGER NOT NULL, step INTEGER NOT NULL,
                 checked INTEGER NOT NULL, PRIMARY KEY(station,day)
             );
             INSERT INTO samples VALUES
                 ('tempf', 88200, 0, 0, 12.5),
                 ('tempf', 88200, 2, 300, 11.0),
                 ('dailyrainin', 88200, 1, 60, 2.5),
                 ('windspeedmph', 88200, 2, 300, 18.0);
             INSERT INTO fetched VALUES ('02:00:00:00:00:01',86400,89100,300,90000);",
        )?;
        db.execute("INSERT INTO prefs VALUES(1,?)", [legacy.to_string()])?;
    }

    let original = fs::read(&path)?;
    let (path, cfg) = active(root)?;
    assert_eq!(path, root.join("rosnicka.data"));
    assert_eq!(fs::read(root.join("weather.sqlite3"))?, original);
    assert!(!cfg.check_for_updates && cfg.location.is_none());
    assert!(cfg.provider == Provider::OpenMeteo);
    cfg.save(&path)?;
    let mut conn = db::open(&path)?;
    let saved: String = conn.query_row("SELECT json FROM prefs WHERE id=1", [], |r| r.get(0))?;
    let saved: Value = serde_json::from_str(&saved)?;
    for (field, value) in legacy.as_object().unwrap() {
        assert_eq!(&saved[field], value, "preference {field}");
    }
    let next = Sample {
        key: "tempf",
        ts: 88260,
        source: LAN,
        step: 0,
        value: 13.,
    };
    assert_eq!(db::insert(&mut conn, &[next])?, 1);
    let folder = root.join("backup");
    fs::create_dir(&folder)?;
    backup(&path, &folder, Lang::En)?;
    let (backup, restored) = select(root, &folder, Lang::En)?;
    assert_eq!(backup, folder.join("rosnicka.data"));
    assert!(restored == cfg);
    let selector: PathBuf = serde_json::from_slice(&fs::read(root.join("database.json"))?)?;
    assert_eq!(selector, backup);
    assert_eq!(active(root)?.0, backup);
    let mut conn = db::open(&backup)?;
    assert_eq!(db::insert(&mut conn, &[next])?, 0);
    // The old prefix is still honoured. The rolling lookback also covers part of yesterday.
    assert!(
        cloud::plan(&conn, &restored.mac, 90000, 1, false)?
            .iter()
            .all(|w| w.end < 86400)
    );
    let metric = METRICS.iter().position(|m| m.key == "tempf").unwrap();
    let view = db::view(
        &conn,
        db::Query {
            metric,
            ..Default::default()
        },
        90000,
    )?;
    assert_eq!(
        view.chart
            .points
            .iter()
            .map(|p| p.sample("tempf"))
            .collect::<Vec<_>>(),
        [
            Sample {
                ts: 88200,
                value: 12.5,
                ..next
            },
            next
        ]
    );
    assert_eq!(
        view.latest["dailyrainin"],
        Sample {
            key: "dailyrainin",
            ts: 88200,
            source: SD,
            step: 60,
            value: 2.5
        }
    );
    assert_eq!(
        view.latest["windspeedmph"],
        Sample {
            key: "windspeedmph",
            ts: 88200,
            source: CLOUD,
            step: 300,
            value: 18.
        }
    );
    Ok(())
}

#[test]
fn saved_forecast_choices_keep_their_names_and_coordinate_scale() -> Result<()> {
    let location = json!({"name":"Sample", "lat":12345, "lon":-25000, "zone":"UTC"});
    for (name, provider) in [
        ("OpenMeteo", Provider::OpenMeteo),
        ("MetNorway", Provider::MetNorway),
        ("Aladin", Provider::Aladin),
    ] {
        let cfg: Settings = serde_json::from_value(json!({"provider":name,"location":location}))?;
        assert!(cfg.provider == provider);
        assert_eq!(cfg.location.as_ref().unwrap().coords(), (1.2345, -2.5));
        let saved = serde_json::to_value(cfg)?;
        assert_eq!(saved["provider"], name);
        assert_eq!(saved["location"], location);
    }
    Ok(())
}

#[test]
fn older_v1_archive_and_unfinished_request_keep_their_data() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("rosnicka.data");
    db::init(&path)?;
    {
        let db = db::open(&path)?;
        db.execute_batch(
            "DROP TABLE history_requests;
             DROP TABLE history_failures;
             INSERT INTO samples VALUES ('tempf',100,0,0,12.5);
             INSERT INTO prefs VALUES (1,'{\"days\":1460,\"interval\":5}');
             INSERT INTO fetched VALUES ('station',0,600,300,1200);",
        )?;
    }
    let (_, cfg) = active(dir.path())?;
    assert_eq!(cfg.days, 730);
    cfg.save(&path)?;
    let mut conn = db::open(&path)?;
    let pref: String = conn.query_row("SELECT json FROM prefs", [], |row| row.get(0))?;
    assert_eq!(serde_json::from_str::<Value>(&pref)?["interval"], 5);
    assert!(conn.table_exists(None, "history_requests")?);
    assert!(conn.table_exists(None, "history_failures")?);
    conn.execute_batch(
        "CREATE TRIGGER reject_check BEFORE INSERT ON history_requests
        BEGIN SELECT RAISE(ABORT,'simulated write failure'); END;",
    )?;
    let window = cloud::Window {
        start: 601,
        end: 1200,
        step: 300,
    };
    let reading = Sample {
        key: "tempf",
        ts: 900,
        source: CLOUD,
        step: 300,
        value: 13.,
    };
    assert!(cloud::store(&mut conn, "station", window, &[reading]).is_err());
    let count = |table: &str| {
        conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| {
            r.get::<_, i64>(0)
        })
    };
    assert_eq!(
        (
            count("samples")?,
            count("fetched")?,
            count("history_requests")?
        ),
        (1, 1, 0)
    );
    conn.execute_batch("DROP TRIGGER reject_check")?;
    assert_eq!(cloud::store(&mut conn, "station", window, &[reading])?, 1);
    assert_eq!(cloud::store(&mut conn, "station", window, &[reading])?, 0);
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    assert_eq!(version, 1);
    Ok(())
}

#[test]
fn abrupt_exit_recovers_commits_and_discards_an_unfinished_write() -> Result<()> {
    use std::process::{Command, exit};
    const CHILD: &str = "ROSNICKA_TEST_CRASH_ARCHIVE";
    if let Some(root) = std::env::var_os(CHILD) {
        let root = PathBuf::from(root);
        let mut writer = db::open(&root.join(FILE_NAME))?;
        writer.execute_batch("PRAGMA cache_size=8; PRAGMA wal_autocheckpoint=0;")?;
        writer.execute("INSERT INTO samples VALUES ('tempf',60,0,0,12.5)", [])?;
        let wal = root.join("rosnicka.data-wal");
        let before = fs::metadata(&wal)?.len();
        let tx = writer.transaction()?;
        tx.execute_batch(
            "DELETE FROM samples;
             UPDATE prefs SET json='{}';
             INSERT INTO history_requests VALUES ('test',0,300,300,900,900);
             WITH RECURSIVE ticks(t) AS (
                 VALUES(1) UNION ALL SELECT t+1 FROM ticks WHERE t<20000
             ) INSERT INTO samples SELECT 'humidity',t,1,60,55.0 FROM ticks;",
        )?;
        // Dirty pages reached the log. Bypass Rust destructors and SQLite close.
        assert!(fs::metadata(wal)?.len() > before);
        exit(86);
    }
    let dir = tempfile::tempdir()?;
    let (path, mut cfg) = active(dir.path())?;
    cfg.days = 42;
    cfg.save(&path)?;
    let output = Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "storage::compatibility::abrupt_exit_recovers_commits_and_discards_an_unfinished_write",
            "--nocapture",
        ])
        .env(CHILD, dir.path())
        .output()?;
    assert_eq!(output.status.code(), Some(86), "{output:?}");
    assert!(dir.path().join("rosnicka.data-wal").exists());
    let (reopened, restored) = active(dir.path())?;
    assert_eq!(path, reopened);
    assert!(cfg == restored);
    let conn = db::open(&path)?;
    let mode: String = conn.pragma_query_value(None, "journal_mode", |r| r.get(0))?;
    let sync: i64 = conn.pragma_query_value(None, "synchronous", |r| r.get(0))?;
    assert_eq!(mode, "wal");
    assert_eq!(sync, 2);
    assert_eq!(
        conn.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?,
        "ok"
    );
    let result = conn.query_row(
        "SELECT count(*),sum(value),(SELECT count(*) FROM history_requests) FROM samples",
        [],
        |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, f64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        },
    )?;
    assert_eq!(result, (1, 12.5, 0));
    // The recovered file is still writable.
    conn.execute("INSERT INTO samples VALUES ('tempf',120,0,0,13.0)", [])?;
    Ok(())
}

#[test]
fn incomplete_snapshot_is_never_published() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let target = dir.path().join(FILE_NAME);
    assert!(
        create(&target, Lang::En, |path| {
            fs::write(path, b"unfinished")?;
            Ok(())
        })
        .is_err()
    );
    assert!(!target.exists());
    assert!(
        create(&target, Lang::En, |path| {
            db::init(path)?;
            anyhow::bail!("simulated disk failure")
        })
        .is_err()
    );
    assert!(!target.exists());
    Ok(())
}
