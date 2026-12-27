use crate::{
    online::{self, Feed},
    weather::Lang,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Location {
    pub name: String,
    lat: i32,
    lon: i32,
    #[serde(flatten)]
    extra: serde_json::Map<String, Value>,
}

impl Location {
    pub fn new(name: String, lat: f64, lon: f64) -> Option<Self> {
        if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
            return None;
        }
        Some(Self {
            name,
            lat: (lat * 1e4).round() as i32,
            lon: (lon * 1e4).round() as i32,
            extra: Default::default(),
        })
    }

    pub fn recover(mut raw: Value, recovered: &mut bool) -> Option<Self> {
        let fields = raw.as_object_mut()?;
        if !fields.get("name").is_some_and(Value::is_string) {
            *recovered |= fields.contains_key("name");
            fields.insert("name".into(), Value::String(String::new()));
        }
        if let Some(zone) = fields.get("zone")
            && !zone.is_null()
            && !zone
                .as_str()
                .is_some_and(|s| s.parse::<chrono_tz::Tz>().is_ok())
        {
            fields.remove("zone");
        }
        let loc: Self = serde_json::from_value(raw).ok()?;
        ((-900_000..=900_000).contains(&loc.lat) && (-1_800_000..=1_800_000).contains(&loc.lon))
            .then_some(loc)
    }

    pub fn coords(&self) -> (f64, f64) {
        (self.lat as f64 / 1e4, self.lon as f64 / 1e4)
    }

    pub fn label(&self) -> String {
        if !self.name.is_empty() {
            return self.name.clone();
        }
        let (lat, lon) = self.coords();
        format!("{lat:.4}°, {lon:.4}°")
    }
}

pub fn search(query: String, lang: Lang) -> Result<Vec<Location>> {
    let request = online::client()?
        .get("https://geocoding-api.open-meteo.com/v1/search")
        .query(&[
            ("name", query.as_str()),
            ("count", "5"),
            ("language", lang.t("cs", "en")),
        ]);
    let response: Value = serde_json::from_slice(&online::bytes(request)?)?;
    Ok(response["results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            let name = ["name", "admin1", "country"]
                .iter()
                .filter_map(|k| v[k].as_str())
                .collect::<Vec<_>>()
                .join(", ");
            Location::new(name, v["latitude"].as_f64()?, v["longitude"].as_f64()?)
        })
        .collect())
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Provider {
    #[default]
    OpenMeteo,
    MetNorway,
    Aladin,
}
impl Provider {
    pub fn name(self) -> &'static str {
        match self {
            Self::OpenMeteo => "Open-Meteo",
            Self::MetNorway => "MET Norway",
            Self::Aladin => "ČHMÚ ALADIN",
        }
    }
    pub fn site(self) -> &'static str {
        match self {
            Self::OpenMeteo => "https://open-meteo.com/",
            Self::MetNorway => "https://www.met.no/",
            Self::Aladin => {
                "https://www.chmi.cz/predpoved-pocasi/meteogramy-aladin/meteogram-pro-bod-na-mape"
            }
        }
    }

    pub fn fetch(self, location: &Location) -> Result<Vec<Hour>> {
        let (lat, lon) = location.coords();
        let client = online::client()?;
        let request = match self {
            Self::OpenMeteo => client
                .get("https://api.open-meteo.com/v1/forecast")
                .query(&[("latitude", lat), ("longitude", lon)])
                .query(&[
                    (
                        "hourly",
                        "temperature_2m,precipitation,wind_speed_10m,cloud_cover",
                    ),
                    ("timeformat", "unixtime"),
                    ("wind_speed_unit", "ms"),
                    ("forecast_days", "4"),
                ]),
            Self::MetNorway => client
                .get("https://api.met.no/weatherapi/locationforecast/2.0/compact")
                .query(&[("lat", lat), ("lon", lon)]),
            Self::Aladin => client
                .get("https://data-provider.chmi.cz/api/graphs/graf.meteogram")
                .query(&[("x", lon), ("y", lat)]),
        };
        let response = serde_json::from_slice(&online::bytes(request)?)?;
        self.parse(&response)
    }

    fn parse(self, json: &Value) -> Result<Vec<Hour>> {
        let hours: Vec<_> = match self {
            Self::OpenMeteo => {
                let h = &json["hourly"];
                h["time"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .filter_map(|(i, ts)| {
                        let ts = ts.as_i64()?;
                        // Open-Meteo stamps precipitation at the end of the accumulation hour.
                        let rain = (h["time"][i + 1].as_i64() == ts.checked_add(3600))
                            .then(|| h["precipitation"][i + 1].as_f64())
                            .flatten();
                        Some(Hour {
                            ts,
                            temp: h["temperature_2m"][i].as_f64()?,
                            rain,
                            wind_ms: h["wind_speed_10m"][i].as_f64(),
                            clouds: h["cloud_cover"][i].as_f64(),
                        })
                    })
                    .collect()
            }
            Self::Aladin => json["data"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|row| {
                    Some(Hour {
                        ts: chrono::DateTime::parse_from_rfc3339(row["validityTime"].as_str()?)
                            .ok()?
                            .timestamp(),
                        temp: row["t2m"].as_f64()?,
                        // ČHMÚ reports a rate in mm/h at the model validity time.
                        rain: row["prec"].as_f64(),
                        wind_ms: row["windSpeed"].as_f64(),
                        clouds: row["cloudsTot"].as_f64(),
                    })
                })
                .collect(),
            Self::MetNorway => json["properties"]["timeseries"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|row| {
                    let data = &row["data"];
                    let details = &data["instant"]["details"];
                    let next = data["next_1_hours"].as_object()?;
                    Some(Hour {
                        ts: chrono::DateTime::parse_from_rfc3339(row["time"].as_str()?)
                            .ok()?
                            .timestamp(),
                        temp: details["air_temperature"].as_f64()?,
                        rain: next.get("details")?["precipitation_amount"].as_f64(),
                        wind_ms: details["wind_speed"].as_f64(),
                        clouds: details["cloud_area_fraction"].as_f64(),
                    })
                })
                .collect(),
        };
        ensure!(!hours.is_empty(), "No hourly forecast");
        Ok(hours)
    }
}

pub struct Hour {
    pub ts: i64,
    pub temp: f64,
    pub rain: Option<f64>,
    pub wind_ms: Option<f64>,
    pub clouds: Option<f64>,
}

#[derive(Default)]
pub struct Forecast {
    pub editing: bool,
    pub query: String,
    pub lat: String,
    pub lon: String,
    pub invalid: bool,
    pub matches: Feed<Vec<Location>>,
    pub sources: [Feed<Vec<Hour>>; 3],
    pub day: Option<chrono::NaiveDate>,
}

pub fn sample(at: i64, provider: Provider) -> Vec<Hour> {
    (0..48)
        .map(|h| {
            let ts = at / 3600 * 3600 + h * 3600;
            let phase = (ts / 3600 % 24) as f64;
            let wave = ((phase - 8.) * std::f64::consts::TAU / 24.).sin();
            Hour {
                ts,
                temp: 16.
                    + wave * 6.
                    + if provider == Provider::MetNorway {
                        1.5
                    } else {
                        0.
                    },
                rain: Some(if (7..11).contains(&(h % 24)) { 1.2 } else { 0. }),
                wind_ms: Some(3. + wave),
                clouds: Some((50. - wave * 35.).round()),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aligns_hourly_rain_and_preserves_missing_values() -> Result<()> {
        let a = Provider::OpenMeteo.parse(&serde_json::json!({"hourly":{"time":[0,3600,10800],
            "temperature_2m":[5,6,7],"precipitation":[5,2,7]}}))?;
        let b = Provider::MetNorway.parse(&serde_json::json!({"properties":{"timeseries":[
            {"time":"1970-01-01T00:00:00Z","data":{"instant":{"details":{"air_temperature":5}},
            "next_1_hours":{"details":{"precipitation_amount":2}}}}]}}))?;
        assert_eq!(a[0].ts, b[0].ts);
        assert_eq!(a[0].rain, Some(2.));
        assert_eq!(a[0].rain, b[0].rain);
        assert_eq!(a[1].rain, None);
        assert_eq!(a[2].clouds, None);
        assert!(Provider::MetNorway.parse(&Value::Null).is_err());
        Ok(())
    }
    #[test]
    fn aladin_uses_the_supplied_validity_time_and_hourly_rate() -> Result<()> {
        let data = Provider::Aladin.parse(&serde_json::json!({"data":[
            {"validityTime":"1970-01-01T01:00:00+01:00","t2m":3.5,"windSpeed":2.5,"cloudsTot":80,"prec":0.4},
            {"validityTime":"1970-01-01T02:00:00+01:00","t2m":4.0}
        ]}))?;
        assert_eq!(data[0].ts, 0);
        assert_eq!(data[0].temp, 3.5);
        assert_eq!(data[0].rain, Some(0.4));
        assert_eq!(data[0].clouds, Some(80.));
        assert_eq!(data[0].wind_ms, Some(2.5));
        assert_eq!(data[1].rain, None);
        assert!(
            Provider::Aladin
                .parse(&serde_json::json!({"code":200}))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn coordinates_are_checked_and_rounded() {
        for (lat, lon) in [(91., 0.), (0., -181.), (f64::NAN, 0.)] {
            assert!(Location::new(String::new(), lat, lon).is_none());
        }
        let loc = Location::new(String::new(), 1.23456, -2.67891).unwrap();
        assert_eq!(loc.coords(), (1.2346, -2.6789));
    }
}
