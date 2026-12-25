use crate::{
    db::{self, DAY},
    weather::*,
};
use anyhow::{Result, bail, ensure};
use chrono::DateTime;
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

// Plan newest first, leaving a little room for publication lag. Track
// successful windows (including empty ones), never an unsuccessful request.
pub fn plan(
    db: &rusqlite::Connection,
    mac: &str,
    at: i64,
    days: i64,
    force: bool,
) -> Result<Vec<Window>> {
    let mut windows: Vec<Window> = vec![];
    let mut stmt =
        db.prepare("SELECT through,step,checked FROM fetched WHERE day=? AND station=?")?;
    let end = at - 900;
    for offset in 0..days {
        let start = (end / DAY - offset) * DAY;
        let until = (start + DAY - 1).min(end);
        let (step, max_days) = match at - start {
            n if n <= 90 * DAY => (300, 1),
            n if n <= 365 * DAY => (1800, 7),
            n if n <= 730 * DAY => (14400, 28),
            _ => (DAY, 360),
        };
        if !force
            && let Some((through, res, checked)) = stmt
                .query_map(rusqlite::params![start, mac], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                })?
                .next()
                .transpose()?
            && through >= until
            && res <= step
            && (at - start > 2 * DAY || at - checked < 6 * 3600)
        {
            continue;
        }
        if let Some(last) = windows.last_mut()
            && last.step == step
            && last.start == start + DAY
            && last.end - start < max_days * DAY
        {
            last.start = start;
        } else {
            windows.push(Window {
                start,
                end: until,
                step,
            });
        }
    }
    Ok(windows)
}

pub fn store(
    db: &mut rusqlite::Connection,
    mac: &str,
    window: Window,
    data: &[Sample],
) -> Result<usize> {
    let added = db::insert(db, data)?;
    for day in (window.start..=window.end).step_by(DAY as usize) {
        db.execute(
            "INSERT OR REPLACE INTO fetched(day,through,step,station,checked) VALUES(?,?,?,?,?)",
            rusqlite::params![day, window.end.min(day + DAY - 1), window.step, mac, now()],
        )?;
    }
    Ok(added)
}
pub fn client() -> Result<Client> {
    Ok(Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()?)
}
pub fn fetch(client: &Client, keys: &Keys, mac: &str, window: Window) -> Result<Vec<Sample>> {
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
    parse(&response, window)
}

fn parse(v: &Value, window: Window) -> Result<Vec<Sample>> {
    if v["code"] != 0 && v["code"] != "0" {
        bail!("Ecowitt #{}", v["code"].as_i64().unwrap_or(-1));
    }
    let data = &v["data"];
    if data.as_array().is_some_and(Vec::is_empty) {
        return Ok(vec![]);
    }
    ensure!(data.is_object(), "Ecowitt: data");
    let mut result = vec![];
    let mut matched = data.as_object().unwrap().is_empty();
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
            let Ok(ts) = t.parse::<i64>() else { continue };
            if ts < window.start - DAY || ts > (window.end + DAY).min(now() + 300) {
                continue;
            }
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
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history() -> Result<()> {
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
        assert!(parse(&serde_json::json!({"code":40001}), w).is_err());
        Ok(())
    }
    #[test]
    fn missing_windows() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        db::init(&path)?;
        let mut db = db::open(&path)?;
        let at = now() / DAY * DAY + 5000;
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
