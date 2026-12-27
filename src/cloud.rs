mod coverage;
use crate::{db, weather::*};
use anyhow::{Result, bail, ensure};
use chrono::DateTime;
pub use coverage::{HORIZON, Report, assess, defer, plan};
use reqwest::blocking::Client;
use serde_json::Value;
use std::time::Duration;

#[derive(Clone, Default)]
pub struct Keys {
    pub app: String,
    pub api: String,
}
impl Keys {
    pub fn load() -> Self {
        #[cfg(windows)]
        if let Ok(entry) = keyring::Entry::new("Rosnicka", "Ecowitt")
            && let Ok(secret) = entry.get_password()
            && let Some((app, api)) = secret.split_once('\n')
        {
            return Self {
                app: app.into(),
                api: api.into(),
            };
        }
        Self {
            app: std::env::var("ECOWITT_APPLICATION_KEY").unwrap_or_default(),
            api: std::env::var("ECOWITT_API_KEY").unwrap_or_default(),
        }
    }
    #[cfg(windows)]
    pub fn save(&self) -> Result<()> {
        let entry = keyring::Entry::new("Rosnicka", "Ecowitt")?;
        if self.app.is_empty() && self.api.is_empty() {
            match entry.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => (),
                Err(e) => return Err(e.into()),
            }
        } else {
            entry.set_password(&format!("{}\n{}", self.app, self.api))?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Window {
    pub start: i64,
    pub end: i64,
    pub step: i64,
}
impl Window {
    fn cycle(self) -> &'static str {
        match self.step {
            300 => "5min",
            1800 => "30min",
            14400 => "4hour",
            _ => "1day",
        }
    }
}

pub fn store(
    db: &mut rusqlite::Connection,
    mac: &str,
    window: Window,
    data: &[Sample],
) -> Result<usize> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let added = db::insert_rows(&tx, data)?;
    let checked = now();
    tx.execute("INSERT INTO history_requests(station,start,until,step,checked,recovered) VALUES(?,?,?,?,?,?)
        ON CONFLICT(station,start,until,step) DO UPDATE SET checked=excluded.checked,
            recovered=coalesce(excluded.recovered,history_requests.recovered)",
        rusqlite::params![mac,window.start,window.end,window.step,checked,(added>0).then_some(checked)])?;
    tx.execute(
        "DELETE FROM history_failures WHERE station=? AND start>=? AND until<=? AND step>=?",
        rusqlite::params![mac, window.start, window.end, window.step],
    )?;
    tx.commit()?;
    Ok(added)
}
pub fn client() -> Result<Client> {
    Ok(Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()?)
}
// A bad time range must not abort recovery of older ranges. Authentication
// and transport errors apply to the entire run and use the worker backoff.
pub enum History {
    Readings(Vec<Sample>),
    InvalidRange(anyhow::Error),
}

pub fn fetch(client: &Client, keys: &Keys, mac: &str, window: Window) -> Result<History> {
    let date = |t| {
        DateTime::from_timestamp(t, 0)
            .unwrap()
            .format("%Y-%m-%d %H:%M:%S")
            .to_string()
    };
    let response = client
        .get("https://api.ecowitt.net/api/v3/device/history")
        .query(&[
            ("application_key", keys.app.as_str()),
            ("api_key", keys.api.as_str()),
            ("mac", mac),
            ("start_date", &date(window.start)),
            ("end_date", &date(window.end)),
            ("cycle_type", window.cycle()),
            (
                "call_back",
                "outdoor,indoor,wind,pressure,solar_and_uvi,rainfall,rainfall_piezo,battery",
            ),
            ("temp_unitid", "1"),
            ("wind_speed_unitid", "7"),
            ("rainfall_unitid", "12"),
            ("pressure_unitid", "3"),
        ])
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json::<Value>())
        .map_err(|e| e.without_url())?;
    history(&response, window)
}

fn history(v: &Value, window: Window) -> Result<History> {
    if v["code"] != 0 && v["code"] != "0" {
        bail!("Ecowitt #{}", v["code"].as_i64().unwrap_or(-1));
    }
    Ok(match parse(v, window) {
        Ok(readings) => History::Readings(readings),
        Err(e) => History::InvalidRange(e),
    })
}

fn parse(v: &Value, window: Window) -> Result<Vec<Sample>> {
    let data = &v["data"];
    if data.as_array().is_some_and(Vec::is_empty) {
        return Ok(vec![]);
    }
    ensure!(data.is_object(), "Ecowitt: data");
    let mut result = vec![];
    let mut matched = data.as_object().unwrap().is_empty();
    let mut has_entries = false;
    let mut in_range = false;
    // At a clipped edge the service can label an aggregate by either
    // endpoint of its bucket. Preserve that real timestamp unchanged.
    let start = window.start - window.step + 1;
    let end = (window.end + window.step - 1).min(now() + 300);
    for m in METRICS {
        let (group, field) = m.cloud.split_once('.').unwrap();
        let channel = if field == "1_hour" && data[group][field].is_null() {
            &data[group]["hourly"]
        } else {
            &data[group][field]
        };
        if channel.is_null() {
            continue;
        }
        let list = &channel["list"];
        if list.as_array().is_some_and(Vec::is_empty) {
            matched = true;
            continue;
        }
        let Some(list) = list.as_object() else {
            continue;
        };
        matched = true;
        for (t, reading) in list {
            has_entries = true;
            let Ok(ts) = t.parse::<i64>() else { continue };
            if ts < start || ts > end {
                continue;
            }
            in_range = true;
            if let Some(value) = reading
                .as_f64()
                .or_else(|| reading.as_str()?.parse().ok())
                .and_then(|val| m.convert(val, channel["unit"].as_str().unwrap_or("")))
            {
                result.push(Sample {
                    key: m.key,
                    ts,
                    value,
                    source: CLOUD,
                    step: window.step,
                });
            }
        }
    }
    ensure!(matched, "Ecowitt: data/list");
    // A shifted or malformed response says nothing about the requested range.
    // Fail before store() so it remains eligible for recovery.
    ensure!(
        !has_entries || in_range,
        "Ecowitt: měření mimo požadované období / Readings outside requested period"
    );
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use db::DAY;
    #[test]
    fn history_response() -> Result<()> {
        let w = Window {
            start: 0,
            end: 300,
            step: 300,
        };
        let values = parse(
            &serde_json::json!({"code":0,"data":{"outdoor":{"temperature":{"unit":"℃","list":{"100":"-1.4","200":"-","90400":"8"}}}}}),
            w,
        )?;
        assert_eq!(values.len(), 1);
        assert_eq!(values[0].value, -1.4);
        assert!(parse(&serde_json::json!({"code":0,"data":{"outdoor":{"temperature":{"list":{"3600":"11","3900":"12"}}}}}), w).is_err());
        assert!(history(&serde_json::json!({"code":40001}), w).is_err());
        Ok(())
    }
    #[test]
    fn clipped_request_accepts_a_bucket_label_but_rejects_a_shifted_payload() -> Result<()> {
        let w = Window {
            start: 1_700_000_401,
            end: 1_700_000_999,
            step: 1800,
        };
        let bucket = w.start.div_euclid(w.step) * w.step;
        let response = |ts: i64| serde_json::json!({"code":0,"data":{"outdoor":{"temperature":{"list":{ts.to_string():"11"}}}}});
        for ts in [bucket, bucket + w.step] {
            let History::Readings(values) = history(&response(ts), w)? else {
                panic!("unexpectedly rejected a bucket endpoint");
            };
            assert_eq!(values.len(), 1);
            assert_eq!((values[0].ts, values[0].step), (ts, 1800));
        }
        assert!(matches!(
            history(&response(w.start + 3600), w)?,
            History::InvalidRange(_)
        ));
        Ok(())
    }

    #[test]
    fn missing_windows() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        db::init(&path)?;
        let mut db = db::open(&path)?;
        let at = now() + 60;
        let windows = plan(&db, "test", at, 1460, false)?;
        assert_eq!(windows.first().unwrap().end, at - 900);
        for pair in windows.windows(2) {
            assert_eq!(pair[0].start, pair[1].end + 1);
        }
        for w in windows {
            assert!(
                w.end - w.start
                    < match w.step {
                        300 => DAY,
                        1800 => 7 * DAY,
                        14400 => 28 * DAY,
                        _ => 360 * DAY,
                    }
            );
            store(&mut db, "test", w, &[])?;
        }
        assert!(plan(&db, "test", at, 1460, false)?.is_empty());
        assert!(!plan(&db, "other", at, 90, false)?.is_empty());
        assert_eq!(plan(&db, "test", at + 3600, 1460, false)?.len(), 1);
        Ok(())
    }
}
