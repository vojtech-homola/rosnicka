//! Archive-local preferences. A bad field must never block startup.
use crate::{
    cloud::Keys,
    db,
    forecast::{Location, Provider},
    weather::Lang,
};
use anyhow::{Result, ensure};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{net::Ipv4Addr, path::Path};

const FORMAT: u64 = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Appearance {
    #[default]
    System,
    Dark,
    Light,
}

fn valid_mac(mac: &str) -> bool {
    mac.split(':').count() == 6
        && mac
            .split(':')
            .all(|s| s.len() == 2 && s.chars().all(|c| c.is_ascii_hexdigit()))
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Value")]
pub struct Settings {
    pub format_version: u64,
    pub lang: Lang,
    pub theme: Appearance,
    pub port: u16,
    pub listen: bool,
    pub ip: String,
    pub tray: bool,
    pub startup: bool,
    pub check_for_updates: bool,
    pub last_update_check: i64,
    pub cloud: bool,
    pub mac: String,
    pub days: i64,
    pub location: Option<Location>,
    pub provider: Provider,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
    #[serde(skip)]
    pub recovered: bool,
    #[serde(skip)]
    pub unavailable_provider: Option<Value>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            format_version: FORMAT,
            lang: Lang::Cs,
            theme: Appearance::System,
            port: 8080,
            listen: false,
            ip: String::new(),
            tray: true,
            startup: false,
            check_for_updates: false,
            last_update_check: 0,
            cloud: false,
            mac: String::new(),
            days: 90,
            location: None,
            provider: Default::default(),
            extra: Map::new(),
            recovered: false,
            unavailable_provider: None,
        }
    }
}

impl From<Value> for Settings {
    fn from(value: Value) -> Self {
        let Value::Object(mut fields) = value else {
            return Self {
                recovered: true,
                ..Self::default()
            };
        };
        let mut cfg = Self::default();
        // Decode each field independently. Missing values keep the same defaults
        // as a new installation. Keep unrecognized fields for the next save.
        macro_rules! field {
            ($name:ident $(, $valid:expr)?) => {
                match fields.remove(stringify!($name)).map(serde_json::from_value) {
                    None => true,
                    Some(Ok(value)) $(if ($valid)(&value))? => {
                        cfg.$name = value;
                        true
                    }
                    _ => {
                        cfg.recovered = true;
                        false
                    }
                }
            };
        }
        field!(format_version);
        // Version zero used the same flat fields without a version marker.
        // Future conversions belong here, before interpreting individual fields.
        if cfg.format_version == 0 {
            cfg.format_version = FORMAT;
        }
        field!(lang);
        // Prefer a named theme. Older archives stored only the dark-mode switch.
        let has_theme = fields.contains_key("theme") && field!(theme);
        if let Some(dark) = fields.remove("dark")
            && !has_theme
        {
            match dark.as_bool() {
                Some(true) => cfg.theme = Appearance::Dark,
                Some(false) => cfg.theme = Appearance::Light,
                None => cfg.recovered = true,
            }
        }
        field!(tray);
        field!(startup);
        field!(check_for_updates);
        field!(last_update_check, |t: &i64| *t >= 0);
        field!(days, |n| (1..=1460).contains(n));
        cfg.days = cfg.days.min(730);
        // Keep valid old interval settings for rollback only.
        if fields
            .get("interval")
            .is_some_and(|v| !v.as_i64().is_some_and(|n| (1..=240).contains(&n)))
        {
            fields.remove("interval");
        }
        // Keep valid old zones in extra for rollback. They no longer control local time.
        if let Some(zone) = fields.get("zone")
            && !zone
                .as_str()
                .is_some_and(|s| s.parse::<chrono_tz::Tz>().is_ok())
        {
            fields.remove("zone");
        }

        field!(listen);
        // A bad filter must never open the receiver to additional hosts.
        let valid_port = field!(port, |port: &u16| *port != 0);
        let valid_ip = field!(ip, |s: &String| s.is_empty()
            || s.parse::<Ipv4Addr>().is_ok());
        cfg.listen &= valid_port && valid_ip;
        field!(cloud);
        field!(mac, |s: &String| s.is_empty() || valid_mac(s));
        if cfg.cloud && cfg.mac.is_empty() {
            cfg.cloud = false;
            cfg.recovered = true;
        }

        if let Some(raw) = fields.remove("provider") {
            match serde_json::from_value(raw.clone()) {
                Ok(provider) => cfg.provider = provider,
                Err(_) => {
                    // Never redirect a saved location to another service on recovery.
                    cfg.unavailable_provider = Some(raw);
                    cfg.recovered = true;
                }
            }
        }
        if let Some(raw) = fields.remove("location").filter(|v| !v.is_null()) {
            cfg.location = Location::recover(raw, &mut cfg.recovered);
            cfg.recovered |= cfg.location.is_none();
        }
        cfg.extra = fields;
        cfg
    }
}

// A truncated object may still have complete leading fields. Only trust values
// the JSON parser finished, never guess at delimiters or incomplete values.
fn recover_prefix(bytes: &[u8]) -> Settings {
    use serde::de::{Deserializer, MapAccess, Visitor};
    struct Prefix<'a>(&'a mut Map<String, Value>);
    impl<'de> Visitor<'de> for Prefix<'_> {
        type Value = ();
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a settings object")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
            while let Some((key, value)) = map.next_entry()? {
                self.0.insert(key, value);
            }
            Ok(())
        }
    }
    let mut fields = Map::new();
    let _ = serde_json::Deserializer::from_slice(bytes).deserialize_map(Prefix(&mut fields));
    // The missing suffix might include access restrictions or a provider choice.
    if fields.contains_key("location") && !fields.contains_key("provider") {
        fields.insert("provider".into(), Value::Null);
    }
    Settings {
        recovered: true,
        format_version: FORMAT,
        listen: false,
        cloud: false,
        check_for_updates: false,
        startup: false,
        ..Settings::from(Value::Object(fields))
    }
}

impl Settings {
    pub fn load(path: &Path) -> Result<Self> {
        let db = db::open(path)?;
        // Read bytes so malformed UTF-8 cannot turn a preference into a startup error.
        let saved = db
            .query_row(
                "SELECT CAST(json AS BLOB) FROM prefs WHERE id=1",
                [],
                |row| row.get::<_, Vec<u8>>(0),
            )
            .optional();
        Ok(match saved {
            Ok(None) => Self::default(),
            Ok(Some(bytes)) => {
                serde_json::from_slice(&bytes).unwrap_or_else(|_| recover_prefix(&bytes))
            }
            // The archive is open. An unreadable preference record must not
            // keep the user from accessing the observations in it.
            Err(_) => Self {
                recovered: true,
                ..Self::default()
            },
        })
    }

    fn encoded(&self) -> Result<Value> {
        let mut saved = serde_json::to_value(self)?;
        // Older executables can still display fixed themes and use light for System.
        saved["dark"] = Value::Bool(self.theme == Appearance::Dark);
        if let Some(provider) = &self.unavailable_provider {
            saved["provider"] = provider.clone();
        }
        Ok(saved)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let mut db = db::open(path)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut saved = self.encoded()?;
        if self.format_version > FORMAT {
            // An older executable can edit recognized fields without downgrading
            // an unfamiliar format or rewriting untouched values in its own shape.
            let raw: String =
                tx.query_row("SELECT json FROM prefs WHERE id=1", [], |row| row.get(0))?;
            let mut original: Map<String, Value> = serde_json::from_str(&raw)?;
            let before = Self::from(Value::Object(original.clone())).encoded()?;
            for (key, value) in saved.as_object().unwrap() {
                if before.get(key) != Some(value) {
                    original.insert(key.clone(), value.clone());
                }
            }
            saved = Value::Object(original);
        }
        tx.execute(
            "INSERT INTO prefs(id,json) VALUES(1,?) ON CONFLICT(id) DO UPDATE SET json=excluded.json",
            [serde_json::to_string(&saved)?],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn recovery_notice(&self) -> &'static str {
        if self.recovered {
            self.lang.t(
                "Část nastavení se nepodařilo načíst. Zkontrolujte nastavení před uložením.",
                "Some settings could not be loaded. Review settings before saving.",
            )
        } else {
            ""
        }
    }

    pub fn validate(&self, keys: &Keys) -> Result<()> {
        let t = self.lang;
        ensure!(
            !self.listen
                || (self.port != 0 && (self.ip.is_empty() || self.ip.parse::<Ipv4Addr>().is_ok())),
            "{}",
            t.t("Zkontrolujte IP a port.", "Check the IP and port.")
        );
        ensure!(
            !self.cloud || (valid_mac(&self.mac) && !keys.app.is_empty() && !keys.api.is_empty()),
            "{}",
            t.t(
                "Vyplňte MAC adresu a oba klíče.",
                "Enter the MAC address and both keys."
            )
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn named_themes_and_legacy_switches_survive_reopening() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("rosnicka.data");
        db::init(&path)?;
        let db = db::open(&path)?;
        assert_eq!(Settings::load(&path)?.theme, Appearance::System);
        for (input, expected, recovered) in [
            (json!({"dark":true}), Appearance::Dark, false),
            (json!({"dark":false}), Appearance::Light, false),
            (
                json!({"theme":"System","dark":true}),
                Appearance::System,
                false,
            ),
            (
                json!({"theme":"Light","dark":true}),
                Appearance::Light,
                false,
            ),
            (json!({"theme":"Dark"}), Appearance::Dark, false),
            (
                json!({"theme":"Unknown","dark":true}),
                Appearance::Dark,
                true,
            ),
            (json!({"theme":123}), Appearance::System, true),
        ] {
            db.execute(
                "INSERT OR REPLACE INTO prefs VALUES(1,?)",
                [input.to_string()],
            )?;
            let cfg = Settings::load(&path)?;
            assert_eq!((cfg.theme, cfg.recovered), (expected, recovered));
            cfg.save(&path)?;
            let saved = Settings::load(&path)?;
            assert_eq!(saved.theme, expected);
            assert!(!saved.recovered);
            let raw: String =
                db.query_row("SELECT json FROM prefs WHERE id=1", [], |r| r.get(0))?;
            assert_eq!(
                serde_json::from_str::<Value>(&raw)?["dark"],
                expected == Appearance::Dark
            );
        }
        Ok(())
    }

    #[test]
    fn damaged_fields_do_not_discard_valid_neighbors_or_enable_connections() -> Result<()> {
        let cfg: Settings = serde_json::from_value(json!({
            "lang":"En", "zone":"Not/AZone", "interval":i64::MAX, "days":0,
            "listen":true, "port":8765, "ip":"invalid", "mac":42, "cloud":true,
            "last_update_check":-1, "tray":false, "provider":"RemovedService",
            "location":{"name":true, "zone":"Unknown", "lat":10000,"lon":-20000},
            "dark":true
        }))?;
        assert!(
            cfg.recovered && cfg.lang == Lang::En && cfg.theme == Appearance::Dark && !cfg.tray
        );
        assert!(cfg.encoded()?.get("zone").is_none());
        assert_eq!((cfg.days, cfg.last_update_check), (90, 0));
        assert!(!cfg.extra.contains_key("interval"));
        assert_eq!(cfg.port, 8765);
        assert!(!cfg.listen && !cfg.cloud);
        assert_eq!(cfg.encoded()?["provider"], "RemovedService");
        let loc = cfg.location.unwrap();
        assert_eq!(loc.coords(), (1., -2.));
        assert!(serde_json::to_value(&loc)?.get("zone").is_none());
        assert!(loc.name.is_empty());

        for bad in [json!(0), json!(-1), json!(65536), json!("8080")] {
            let cfg: Settings = serde_json::from_value(json!({
                "listen":true, "port":bad, "ip":"127.0.0.1",
                "location":{"lat":900001, "lon":0}, "provider":"Aladin"
            }))?;
            assert!(cfg.recovered && !cfg.listen && cfg.location.is_none());
            assert!(cfg.provider == Provider::Aladin);
            assert_eq!(cfg.ip, "127.0.0.1");
            assert_eq!(cfg.port, 8080);
        }
        Ok(())
    }

    #[test]
    fn broken_preferences_start_safely_without_overwriting_the_record() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("archive");
        db::init(&path)?;
        let db = db::open(&path)?;
        let put = |bytes: &[u8]| db.execute("INSERT OR REPLACE INTO prefs VALUES(1,?)", [bytes]);
        for raw in [b"".as_slice(), b"broken", b"[]", b"null", b"\xff\xfe"] {
            put(raw)?;
            let cfg = Settings::load(&path)?;
            assert!(cfg.recovered);
            assert_eq!(cfg.encoded()?, Settings::default().encoded()?);
            let original: Vec<u8> =
                db.query_row("SELECT json FROM prefs WHERE id=1", [], |row| row.get(0))?;
            assert_eq!(original, raw);
        }
        put(br#"{"dark":true,"lang":"En","listen":true,"startup":true,"check_for_updates":true,"interval":5,"ip":"127"#)?;
        let cfg = Settings::load(&path)?;
        assert!(cfg.theme == Appearance::Dark && cfg.lang == Lang::En && cfg.recovered);
        assert_eq!(cfg.extra["interval"], 5);
        assert!(!cfg.listen && !cfg.cloud && !cfg.check_for_updates && !cfg.startup);
        cfg.save(&path)?;
        assert!(!Settings::load(&path)?.recovered);
        Ok(())
    }

    #[test]
    fn preserve_unknown_parameters_across_skipped_settings_versions() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("archive");
        db::init(&path)?;
        let db = db::open(&path)?;
        for version in [0, FORMAT, FORMAT + 10] {
            let mut raw = json!({
                "format_version":version, "lang":"En", "provider":"Future",
                "extraSensor":{"modes":[1,2]}, "days":{"newShape":10},
                "location":{"name":"Sample", "lat":10000, "lon":20000, "zone":"UTC", "elevation":100}
            });
            db.execute(
                "INSERT OR REPLACE INTO prefs VALUES(1,?)",
                [raw.to_string()],
            )?;
            let mut cfg = Settings::load(&path)?;
            assert_eq!(cfg.days, 90);
            assert!(cfg.lang == Lang::En);
            cfg.theme = Appearance::Dark;
            cfg.save(&path)?;
            let text: String =
                db.query_row("SELECT json FROM prefs WHERE id=1", [], |r| r.get(0))?;
            let saved: Value = serde_json::from_str(&text)?;
            assert_eq!(saved["provider"], raw["provider"]);
            assert_eq!(saved["extraSensor"], raw["extraSensor"]);
            assert_eq!(saved["location"], raw["location"]);
            if version > FORMAT {
                raw["dark"] = json!(true);
                raw["theme"] = json!("Dark");
                assert_eq!(saved, raw);
            } else {
                assert_eq!(saved["format_version"], FORMAT);
                assert_eq!(saved["days"], 90);
            }
            assert_eq!(Settings::load(&path)?.theme, Appearance::Dark);
        }
        Ok(())
    }
}
