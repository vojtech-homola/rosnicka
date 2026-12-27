//! Shared station vocabulary. All adapters emit UTC seconds and metric values.
use chrono::{NaiveDateTime, Utc};
use std::collections::HashMap;

// Interpret local station times and display all observations and forecasts in Prague.
pub const LOCAL_TZ: chrono_tz::Tz = chrono_tz::Europe::Prague;

pub const MAX_GAP: i64 = 330;

pub const LAN: i64 = 0;
pub const SD: i64 = 1;
pub const CLOUD: i64 = 2;

#[derive(Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum Lang {
    #[default]
    Cs,
    En,
}
impl Lang {
    pub fn t<'a>(self, cs: &'a str, en: &'a str) -> &'a str {
        match self {
            Self::Cs => cs,
            Self::En => en,
        }
    }
    pub fn number(self, value: f64, digits: usize) -> String {
        let s = format!("{value:.digits$}");
        if self == Self::Cs {
            s.replace('.', ",")
        } else {
            s
        }
    }
    pub fn source(self, id: i64) -> &'static str {
        match id {
            LAN => self.t("Stanice", "Station"),
            SD => "SD",
            _ => "Ecowitt",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Metric<'a> {
    pub key: &'a str,
    pub cs: &'a str,
    pub en: &'a str,
    pub unit: &'a str,
    pub cloud: &'static str,
    pub digits: usize,
}
impl<'a> Metric<'a> {
    pub fn name(self, lang: Lang) -> &'a str {
        lang.t(self.cs, self.en)
    }
    pub fn format(self, lang: Lang, v: f64) -> String {
        lang.number(v, self.digits)
    }
    pub fn convert(self, v: f64, unit: &str) -> Option<f64> {
        let unit = unit.trim().to_ascii_lowercase().replace(['°', ' '], "");
        let val = match (self.unit, unit.as_str()) {
            (_, "") => v,
            ("°C", "f" | "℉") => (v - 32.) / 1.8,
            ("°C", "c" | "℃")
            | ("%", "%" | "%rh")
            | ("km/h", "km/h" | "kmh")
            | ("mm", "mm")
            | ("mm/h", "mm/h" | "mm/hr" | "mm")
            | ("hPa", "hpa" | "mbar" | "mb")
            | ("°", "deg" | "degree" | "degrees")
            | ("V", "v")
            | ("kPa", "kpa")
            | ("W/m²", "w/m2" | "w/m²" | "w/m^2")
            | ("", "uvi" | "index" | "uv")
            | ("0/1", "0/1") => v,
            ("km/h", "mph") => v * 1.609344,
            ("km/h", "m/s") => v * 3.6,
            ("km/h", "kn" | "knots") => v * 1.852,
            ("hPa", "inhg") => v * 33.8638866667,
            ("hPa", "mmhg") => v * 1.333224,
            ("kPa", "inhg") => v * 3.38638866667,
            ("kPa", "hpa") => v / 10.,
            ("mm" | "mm/h", "in" | "in/h" | "in/hr" | "inch") => v * 25.4,
            _ => return None,
        };
        let valid = match self.unit {
            "°C" => (-100.0..=100.0).contains(&val),
            "%" => (0.0..=100.0).contains(&val),
            "°" => (0.0..=360.0).contains(&val),
            "hPa" => (200.0..=1200.0).contains(&val),
            _ => (0.0..1e8).contains(&val),
        };
        valid.then_some(val)
    }
}
macro_rules! metrics {
    ($(($key:literal,$cs:literal,$en:literal,$unit:literal,$cloud:literal,$digits:literal)),* $(,)?)=>{
        pub const METRICS: &[Metric<'static>] = &[$(Metric{key:$key,cs:$cs,en:$en,unit:$unit,cloud:$cloud,digits:$digits}),*];
    }
}
// When retiring a metric from the original archive format, move its definition
// here so a direct upgrade from an unversioned backup still has the right unit.
pub const RETIRED_V0: &[Metric<'static>] = &[];

metrics![
    (
        "tempf",
        "Venkovní teplota",
        "Outdoor temperature",
        "°C",
        "outdoor.temperature",
        1
    ),
    (
        "humidity",
        "Venkovní vlhkost",
        "Outdoor humidity",
        "%",
        "outdoor.humidity",
        0
    ),
    (
        "windspeedmph",
        "Rychlost větru",
        "Wind speed",
        "km/h",
        "wind.wind_speed",
        1
    ),
    (
        "windgustmph",
        "Nárazy větru",
        "Wind gust",
        "km/h",
        "wind.wind_gust",
        1
    ),
    (
        "winddir",
        "Směr větru",
        "Wind direction",
        "°",
        "wind.wind_direction",
        0
    ),
    (
        "baromrelin",
        "Relativní tlak",
        "Relative pressure",
        "hPa",
        "pressure.relative",
        1
    ),
    (
        "dailyrainin",
        "Dnešní srážky",
        "Rain today",
        "mm",
        "rainfall.daily",
        2
    ),
    (
        "rainratein",
        "Intenzita srážek",
        "Rain rate",
        "mm/h",
        "rainfall.rain_rate",
        2
    ),
    (
        "solarradiation",
        "Sluneční záření",
        "Solar radiation",
        "W/m²",
        "solar_and_uvi.solar",
        1
    ),
    ("uv", "UV index", "UV index", "", "solar_and_uvi.uvi", 1),
    (
        "tempinf",
        "Vnitřní teplota",
        "Indoor temperature",
        "°C",
        "indoor.temperature",
        1
    ),
    (
        "humidityin",
        "Vnitřní vlhkost",
        "Indoor humidity",
        "%",
        "indoor.humidity",
        0
    ),
    (
        "feelslike",
        "Pocitová teplota",
        "Feels like",
        "°C",
        "outdoor.feels_like",
        1
    ),
    (
        "dewpoint",
        "Rosný bod",
        "Dew point",
        "°C",
        "outdoor.dew_point",
        1
    ),
    (
        "vpd",
        "Deficit tlaku par",
        "Vapour pressure deficit",
        "kPa",
        "outdoor.vpd",
        3
    ),
    (
        "apptemp",
        "Zdánlivá teplota",
        "Apparent temperature",
        "°C",
        "outdoor.app_temp",
        1
    ),
    (
        "windchill",
        "Ochlazení větrem",
        "Wind chill",
        "°C",
        "outdoor.wind_chill",
        1
    ),
    (
        "baromabsin",
        "Absolutní tlak",
        "Absolute pressure",
        "hPa",
        "pressure.absolute",
        1
    ),
    (
        "maxdailygust",
        "Nejsilnější náraz dnes",
        "Peak gust today",
        "km/h",
        "wind.day_max_wind",
        1
    ),
    (
        "winddir_avg10m",
        "Průměrný směr (10 min)",
        "Mean direction (10 min)",
        "°",
        "wind.10_minute_average_wind_direction",
        0
    ),
    (
        "eventrainin",
        "Srážková epizoda",
        "Rain event",
        "mm",
        "rainfall.event",
        2
    ),
    (
        "hourlyrainin",
        "Srážky za hodinu",
        "Rain in last hour",
        "mm",
        "rainfall.1_hour",
        2
    ),
    (
        "rain24hin",
        "Srážky za 24 hodin",
        "Rain in last 24h",
        "mm",
        "rainfall.24_hours",
        2
    ),
    (
        "weeklyrainin",
        "Týdenní srážky",
        "Weekly rain",
        "mm",
        "rainfall.weekly",
        2
    ),
    (
        "monthlyrainin",
        "Měsíční srážky",
        "Monthly rain",
        "mm",
        "rainfall.monthly",
        2
    ),
    (
        "yearlyrainin",
        "Roční srážky",
        "Yearly rain",
        "mm",
        "rainfall.yearly",
        2
    ),
    (
        "totalrainin",
        "Srážky celkem",
        "Total rain",
        "mm",
        "rainfall.total",
        2
    ),
    (
        "indewpoint",
        "Rosný bod uvnitř",
        "Indoor dew point",
        "°C",
        "indoor.dew_point",
        1
    ),
    (
        "infeelslike",
        "Pocitová teplota uvnitř",
        "Indoor feels like",
        "°C",
        "indoor.feels_like",
        1
    ),
    (
        "inapptemp",
        "Zdánlivá teplota uvnitř",
        "Indoor apparent temp.",
        "°C",
        "indoor.app_tempin",
        1
    ),
    (
        "wh65batt",
        "Slabá baterie čidla",
        "Sensor battery low",
        "0/1",
        "battery.wind_sensor",
        0
    ),
    (
        "wh90batt",
        "Baterie WS90",
        "WS90 battery",
        "V",
        "battery.haptic_array_battery",
        2
    ),
    (
        "wh69batt",
        "Slabá baterie WS69",
        "WS69 battery low",
        "0/1",
        "battery.wh69",
        0
    ),
    (
        "rrain_piezo",
        "Piezo · intenzita",
        "Piezo · rain rate",
        "mm/h",
        "rainfall_piezo.rain_rate",
        2
    ),
    (
        "erain_piezo",
        "Piezo · epizoda",
        "Piezo · event",
        "mm",
        "rainfall_piezo.event",
        2
    ),
    (
        "hrain_piezo",
        "Piezo · hodina",
        "Piezo · last hour",
        "mm",
        "rainfall_piezo.1_hour",
        2
    ),
    (
        "drain_piezo",
        "Piezo · dnes",
        "Piezo · daily rain",
        "mm",
        "rainfall_piezo.daily",
        2
    ),
    (
        "wrain_piezo",
        "Piezo · týden",
        "Piezo · weekly rain",
        "mm",
        "rainfall_piezo.weekly",
        2
    ),
    (
        "mrain_piezo",
        "Piezo · měsíc",
        "Piezo · monthly rain",
        "mm",
        "rainfall_piezo.monthly",
        2
    ),
    (
        "yrain_piezo",
        "Piezo · rok",
        "Piezo · yearly rain",
        "mm",
        "rainfall_piezo.yearly",
        2
    ),
    (
        "rain24_piezo",
        "Piezo · 24 hodin",
        "Piezo · last 24h",
        "mm",
        "rainfall_piezo.24_hours",
        2
    ),
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    pub key: &'static str,
    pub ts: i64,
    pub value: f64,
    pub source: i64,
    pub step: i64,
}

pub fn now() -> i64 {
    Utc::now().timestamp()
}

pub fn packet(body: &[u8], received: i64) -> Vec<Sample> {
    let Ok(data) = serde_urlencoded::from_bytes::<HashMap<String, String>>(body) else {
        return vec![];
    };
    let ts = data
        .get("dateutc")
        .and_then(|s| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").ok())
        .map(|t| t.and_utc().timestamp())
        .filter(|t| t.abs_diff(received) <= 300)
        .unwrap_or(received);
    let mut samples: Vec<_> = METRICS
        .iter()
        .filter_map(|m| {
            let v = data
                .get(m.key)
                .or_else(|| match m.key {
                    "rain24hin" => data.get("last24hrainin"),
                    "winddir_avg10m" => data.get("winddir_avg10min"),
                    _ => None,
                })?
                .parse()
                .ok()?;
            let unit = match m.unit {
                "°C" => "F",
                "km/h" => "mph",
                "mm" | "mm/h" => "in",
                "hPa" | "kPa" => "inHg",
                _ => "",
            };
            Some(Sample {
                key: m.key,
                ts,
                value: m.convert(v, unit)?,
                source: LAN,
                step: 0,
            })
        })
        .collect();
    // The console often leaves derived measurements to the dashboard.
    for (temp, humidity, dew) in [
        ("tempf", "humidity", "dewpoint"),
        ("tempinf", "humidityin", "indewpoint"),
    ] {
        let get = |key| samples.iter().find(|p| p.key == key).map(|p| p.value);
        if let (Some(t), Some(h)) = (get(temp), get(humidity))
            && h > 0.
        {
            let g = 17.62 * t / (243.12 + t);
            let d = g + (h / 100.).ln();
            for (key, value) in [
                (dew, 243.12 * d / (17.62 - d)),
                ("vpd", 0.6112 * g.exp() * (1. - h / 100.)),
            ] {
                if (key != "vpd" || temp == "tempf") && !samples.iter().any(|p| p.key == key) {
                    samples.push(Sample {
                        key,
                        value,
                        ts,
                        source: LAN,
                        step: 0,
                    });
                }
            }
        }
    }
    samples
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_keys_keep_their_units_and_source_ids() {
        // SQLite stores no separate unit. Allow new metrics and display order changes.
        for (unit, keys) in [
            (
                "°C",
                "tempf tempinf feelslike dewpoint apptemp windchill indewpoint infeelslike inapptemp",
            ),
            ("%", "humidity humidityin"),
            ("km/h", "windspeedmph windgustmph maxdailygust"),
            ("°", "winddir winddir_avg10m"),
            ("hPa", "baromrelin baromabsin"),
            ("kPa", "vpd"),
            ("mm/h", "rainratein rrain_piezo"),
            (
                "mm",
                "dailyrainin eventrainin hourlyrainin rain24hin weeklyrainin monthlyrainin yearlyrainin totalrainin",
            ),
            (
                "mm",
                "erain_piezo hrain_piezo drain_piezo wrain_piezo mrain_piezo yrain_piezo rain24_piezo",
            ),
            ("W/m²", "solarradiation"),
            ("", "uv"),
            ("0/1", "wh65batt wh69batt"),
            ("V", "wh90batt"),
        ] {
            for key in keys.split_ascii_whitespace() {
                let mut matches = METRICS.iter().chain(RETIRED_V0).filter(|m| m.key == key);
                assert_eq!(matches.next().map(|m| m.unit), Some(unit), "{key}");
                assert!(matches.next().is_none(), "duplicate metric {key}");
            }
        }
        assert_eq!([LAN, SD, CLOUD], [0, 1, 2]);
        // Chart CSV uses the English source names in both interface languages.
        assert_eq!(
            [LAN, SD, CLOUD].map(|s| Lang::En.source(s)),
            ["Station", "SD", "Ecowitt"]
        );
    }

    #[test]
    fn pressure_deficit_and_piezo() {
        let samples = packet(b"vpd=0.25&drain_piezo=1&last24hrainin=2", 100);
        assert_eq!(samples.len(), 3);
        assert!(
            samples
                .iter()
                .any(|s| s.key == "drain_piezo" && s.value == 25.4)
        );
        let vpd = METRICS.iter().find(|m| m.key == "vpd").unwrap();
        assert_eq!(vpd.convert(8., "hPa"), Some(0.8));
        assert_eq!(vpd.convert(0.8, "kPa"), Some(0.8));
        assert!((samples.iter().find(|s| s.key == "vpd").unwrap().value - 0.8466).abs() < 0.001);
    }
    #[test]
    fn imperial_and_privacy() {
        let samples=packet(b"PASSKEY=12345&tempf=68&humidity=50&rainratein=1&baromrelin=29.92&winddir=999&uv=NaN&dateutc=now",100);
        assert_eq!(samples.len(), 6);
        assert_eq!(samples[0].value, 20.);
        assert!(samples.iter().any(|p| p.value == 25.4));
        assert!(
            samples
                .iter()
                .any(|p| p.key == "dewpoint" && (p.value - 9.25).abs() < 0.1)
        );
    }
}
