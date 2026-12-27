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
    assert!(cloud::plan(&conn, &restored.mac, 90000, 1, false)?.is_empty());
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
