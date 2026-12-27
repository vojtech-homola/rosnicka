use crate::weather::*;
use anyhow::{Context, Result};
use chrono::{DateTime, NaiveDateTime, TimeZone};
use std::path::Path;

#[derive(Default)]
pub struct Preview {
    pub data: Vec<Sample>,
    pub skipped: usize,
    pub unknown: Vec<String>,
}

fn normalized(s: &str) -> String {
    s.chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase()
}
fn column(h: &str) -> Option<(&'static Metric<'static>, String)> {
    let (name, unit) = h.split_once(['(', '[']).unwrap_or((h, ""));
    let name = normalized(name);
    let key = match name.as_str() {
        "temperature" | "tempout" | "outtemp" | "outdoortemp" | "tempoutdoor"
        | "outdoortemperature" => "tempf",
        "tempin" | "intemp" | "indoortemp" | "tempindoor" | "indoortemperature" => "tempinf",
        "humidityout" | "outhumidity" | "outdoorhumidity" | "outhumi" | "humidityoutdoor" => {
            "humidity"
        }
        "indoorhumidity" | "inhumidity" | "inhumi" | "humidityindoor" => "humidityin",
        "relative" | "rel" | "relpressure" | "relativepressure" | "relbaro" | "baromrel" => {
            "baromrelin"
        }
        "absolute" | "abs" | "abspressure" | "absolutepressure" | "absbaro" | "baromabs" => {
            "baromabsin"
        }
        "wind" | "windspeed" => "windspeedmph",
        "windgust" | "gust" => "windgustmph",
        "winddirection" | "direction" => "winddir",
        "dailymaxgust" | "maxgust" => "maxdailygust",
        "rainrate" | "rainfallrate" => "rainratein",
        "dayrain" | "dailyrain" | "rainday" | "rainfalltoday" => "dailyrainin",
        "eventrain" | "rainevent" => "eventrainin",
        "hourlyrain" | "rainhour" => "hourlyrainin",
        "weeklyrain" | "weekrain" | "rainweek" => "weeklyrainin",
        "monthlyrain" | "monthrain" | "rainmonth" => "monthlyrainin",
        "yearlyrain" | "yearrain" | "rainyear" => "yearlyrainin",
        "totalrain" | "raintotal" => "totalrainin",
        "piezorainrate" => "rrain_piezo",
        "piezodailyrain" => "drain_piezo",
        "piezohourlyrain" => "hrain_piezo",
        "piezoweeklyrain" => "wrain_piezo",
        "piezomonthlyrain" => "mrain_piezo",
        "piezoyearlyrain" => "yrain_piezo",
        "piezoeventrain" => "erain_piezo",
        "uvindex" | "uvi" => "uv",
        "solar" | "solarrad" | "solarradiation" => "solarradiation",
        _ => name.as_str(),
    };
    let m = METRICS
        .iter()
        .find(|m| m.key == key || normalized(m.en) == key)?;
    let mut unit = unit.trim_end_matches([')', ']']).trim().to_lowercase();
    unit = unit.replace(['°', '�'], "");
    if unit.is_empty()
        && name == m.key
        && (name.ends_with('f') || name.ends_with("mph") || name.ends_with("in"))
    {
        unit = match m.unit {
            "°C" => "f",
            "km/h" => "mph",
            "mm" | "mm/h" => "in",
            "hPa" => "inhg",
            _ => "",
        }
        .into();
    }
    Some((m, unit))
}

fn timestamp(s: &str, utc: bool) -> Option<i64> {
    if let Ok(n) = s.parse::<i64>() {
        return Some(if n > 1_000_000_000_000 { n / 1000 } else { n });
    }
    if let Ok(d) = DateTime::parse_from_rfc3339(s) {
        return Some(d.timestamp());
    }
    for format in [
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y/%m/%d %H:%M:%S",
        "%Y/%m/%d %H:%M",
        "%d.%m.%Y %H:%M:%S",
        "%d.%m.%Y %H:%M",
    ] {
        if let Ok(d) = NaiveDateTime::parse_from_str(s, format) {
            return if utc {
                Some(d.and_utc().timestamp())
            } else {
                LOCAL_TZ
                    .from_local_datetime(&d)
                    .single()
                    .map(|d| d.timestamp())
            };
        }
    }
    None
}

pub fn read(paths: &[std::path::PathBuf], interval: i64) -> Result<Preview> {
    let mut preview = Preview::default();
    for path in paths {
        if let Err(e) = parse(path, interval, &mut preview) {
            preview.unknown.push(format!(
                "{} ({})",
                path.file_name().unwrap_or_default().to_string_lossy(),
                e
            ));
        }
    }
    preview.data.sort_by_key(|s| s.ts);
    preview.unknown.sort();
    preview.unknown.dedup();
    Ok(preview)
}

fn parse(path: &Path, interval: i64, out: &mut Preview) -> Result<()> {
    let bytes = std::fs::read(path)?;
    let text = String::from_utf8_lossy(&bytes).replace('\0', "");
    let text = text.trim_start_matches('\u{feff}');
    let first = text.lines().next().unwrap_or_default();
    let delimiter = (*b",;\t")
        .into_iter()
        .max_by_key(|&d| first.matches(d as char).count())
        .unwrap();
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .flexible(true)
        .trim(csv::Trim::All)
        .from_reader(text.as_bytes());
    let headers = reader.headers()?.clone();
    let find = |keys: &[&str]| {
        headers
            .iter()
            .position(|h| keys.contains(&normalized(h).as_str()))
    };
    let utc = find(&[
        "timestamp",
        "utc",
        "dateutc",
        "utctime",
        "timestamputc",
        "datetimeutc",
    ]);
    let time = utc
        .or_else(|| {
            find(&["datetime", "time", "datetimeutc", "localtime"]).or_else(|| find(&["date"]))
        })
        .context("Time / UTC")?;
    let date = find(&["date"]).filter(|&d| d != time && utc.is_none());
    let mut cols = vec![];
    for (i, h) in headers.iter().enumerate() {
        if i == time || Some(i) == date {
            continue;
        }
        if let Some((m, unit)) = column(h) {
            cols.push((i, m, unit));
        } else {
            out.unknown.push(h.to_owned());
        }
    }
    if cols.is_empty() {
        return Ok(());
    }
    let first_index = out.data.len();
    let mut stamps = Vec::new();
    let limit = now() + 300;
    for row in reader.records() {
        let Ok(r) = row else {
            out.skipped += 1;
            continue;
        };
        if r.get(time).is_none() || date.is_some_and(|d| r.get(d).is_none()) {
            out.skipped += 1;
            continue;
        }
        let stamp = date
            .map(|i| format!("{} {}", &r[i], &r[time]))
            .unwrap_or_else(|| r[time].to_string());
        let Some(ts) = timestamp(&stamp, utc.is_some()).filter(|t| *t >= 946684800 && *t <= limit)
        else {
            out.skipped += 1;
            continue;
        };
        stamps.push(ts);
        let before = out.data.len();
        for (i, m, unit) in &cols {
            if let Some(value) = r
                .get(*i)
                .unwrap_or_default()
                .replace(',', ".")
                .parse()
                .ok()
                .and_then(|v| m.convert(v, unit))
            {
                out.data.push(Sample {
                    key: m.key,
                    ts,
                    value,
                    source: SD,
                    step: interval,
                });
            }
        }
        if before == out.data.len() {
            out.skipped += 1;
        }
    }
    // Estimate each file separately. With fewer than two usable gaps, keep the configured interval.
    let mut deltas: Vec<_> = stamps
        .windows(2)
        .map(|p| (p[1] - p[0]).abs())
        .filter(|s| *s > 0 && *s <= 14400)
        .collect();
    if deltas.len() >= 2 {
        let mid = (deltas.len() - 1) / 2;
        let step = *deltas.select_nth_unstable(mid).1;
        for p in &mut out.data[first_index..] {
            p.step = step;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_english_labels_still_import_as_sd_headers() {
        for (header, expected) in [
            ("Dew point (°C)", "dewpoint"),
            ("Apparent temperature (°C)", "apptemp"),
            ("Rain in last 24h (mm)", "rain24hin"),
            ("Peak gust today (km/h)", "maxdailygust"),
            ("Vapour pressure deficit (kPa)", "vpd"),
        ] {
            assert_eq!(
                column(header).map(|(m, _)| m.key),
                Some(expected),
                "{header}"
            );
        }
    }

    #[test]
    fn local_times_use_prague_and_absolute_timestamps_keep_their_instant() {
        let utc = |s| timestamp(s, true).unwrap();
        assert_eq!(
            timestamp("2025-01-02 13:00", false),
            Some(utc("2025-01-02 12:00"))
        );
        assert_eq!(
            timestamp("2025-07-02 14:00", false),
            Some(utc("2025-07-02 12:00"))
        );
        assert_eq!(timestamp("2025-03-30 02:30", false), None);
        assert_eq!(timestamp("2025-10-26 02:30", false), None);
        let first = timestamp("2025-10-26T02:30:00+02:00", false).unwrap();
        let second = timestamp("2025-10-26T02:30:00+01:00", false).unwrap();
        assert_eq!(second - first, 3600);
        assert_eq!(timestamp(&first.to_string(), false), Some(first));
        assert_eq!(timestamp(&(second * 1000).to_string(), false), Some(second));
    }

    #[test]
    fn sd_interval_is_only_a_per_file_fallback() -> Result<()> {
        let short = tempfile::NamedTempFile::new()?;
        let regular = tempfile::NamedTempFile::new()?;
        std::fs::write(
            short.path(),
            "DateTime,UV\n2025-07-02 10:00,1\n2025-07-02 10:05,2\n",
        )?;
        std::fs::write(
            regular.path(),
            "DateTime,UV\n2025-07-02 11:00,3\n2025-07-02 11:01,4\n2025-07-02 11:02,5\n",
        )?;
        let paths = [short.path().into(), regular.path().into()];
        let a = read(&paths, 300)?;
        let b = read(&paths, 600)?;
        assert_eq!(
            a.data.iter().map(|p| p.step).collect::<Vec<_>>(),
            [300, 300, 60, 60, 60]
        );
        assert_eq!(
            b.data.iter().map(|p| p.step).collect::<Vec<_>>(),
            [600, 600, 60, 60, 60]
        );
        assert!(
            a.data
                .iter()
                .zip(&b.data)
                .all(|(x, y)| x.ts == y.ts && x.value == y.value)
        );
        Ok(())
    }

    #[test]
    fn simultaneous_files() -> Result<()> {
        let file = tempfile::NamedTempFile::new()?;
        let other = tempfile::NamedTempFile::new()?;
        std::fs::write(
            file.path(),
            "DateTime(UTC),Solar Rad(w/m2),Piezo Daily Rain(mm)\n2025/01/02 12:00,120,1,\n2025/01/02 12:01,130,1\n2025/01/02 12:02,135,2\n",
        )?;
        std::fs::write(other.path(), "DateTime,Unsupported\n2025/01/02 12:03,1\n")?;
        let p = read(&[file.path().into(), other.path().into()], 1800)?;
        assert_eq!(p.data.len(), 6);
        assert_eq!(p.data[0].step, 60);
        assert_eq!(p.data[0].ts % 86400, 43200);
        assert_eq!(p.unknown, ["Unsupported"]);
        Ok(())
    }
    #[test]
    fn local_time_and_units() -> Result<()> {
        let file = tempfile::NamedTempFile::new()?;
        std::fs::write(
            file.path(),
            "\u{feff}Date;Time;Outdoor Temperature(°F);Wind (m/s);Mystery\n2025-01-02;13:00;50;2,5;12\n2025-10-26;02:00;56;1;2\n",
        )?;
        let preview = read(&[file.path().into()], 60)?;
        assert_eq!(preview.unknown, ["Mystery"]);
        assert_eq!(preview.skipped, 1);
        assert_eq!(preview.data.len(), 2);
        assert_eq!(preview.data[0].value, 10.);
        assert_eq!(preview.data[0].ts % 86400, 43200);
        assert_eq!(preview.data[1].value, 9.);
        Ok(())
    }
}
