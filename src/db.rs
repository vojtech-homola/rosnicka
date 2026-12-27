use crate::weather::*;
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

pub const DAY: i64 = 86400;
const SCHEMA: i64 = 1;

fn schema(db: &Connection) -> Result<i64> {
    let version = db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))?;
    ensure!(
        (0..=SCHEMA).contains(&version),
        "Nepodporovaná verze databáze / Unsupported database version ({version})"
    );
    Ok(version)
}

pub fn open(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(std::time::Duration::from_secs(10))?;
    schema(&db)?;
    Ok(db)
}

pub fn init(path: &Path) -> Result<()> {
    let mut db = Connection::open(path)?;
    db.busy_timeout(std::time::Duration::from_secs(10))?;
    migrate(&mut db)
}

pub fn migrate(db: &mut Connection) -> Result<()> {
    schema(db)?;
    db.pragma_update(None, "journal_mode", "WAL")?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    // Both new files and the original unversioned archives start at zero.
    // The added table is independent of every query made by the old executable.
    if schema(&tx)? == 0 {
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS samples(
                 key TEXT NOT NULL, ts INTEGER NOT NULL, source INTEGER NOT NULL,
                 step INTEGER NOT NULL, value REAL NOT NULL,
                 PRIMARY KEY(key,ts,source)
             ) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS last_local ON samples(ts DESC) WHERE source=0;
             CREATE TABLE IF NOT EXISTS fetched(
                 station TEXT, day INTEGER, through INTEGER NOT NULL, step INTEGER NOT NULL,
                 checked INTEGER NOT NULL, PRIMARY KEY(station,day)
             );
             CREATE TABLE metric_definitions(
                 key TEXT PRIMARY KEY, unit TEXT NOT NULL, cs TEXT NOT NULL,
                 en TEXT NOT NULL, digits INTEGER NOT NULL
             ) WITHOUT ROWID;",
        )?;
        register_metrics(&tx, RETIRED_V0)?;
        tx.pragma_update(None, "user_version", 1)?;
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS prefs(id INTEGER PRIMARY KEY, json TEXT NOT NULL)",
    )?;
    register_metrics(&tx, METRICS)?;
    tx.commit()?;
    Ok(())
}

fn register_metrics(db: &Connection, metrics: &[Metric]) -> Result<()> {
    let mut add = db.prepare(
        "INSERT INTO metric_definitions(key,unit,cs,en,digits) VALUES(?,?,?,?,?)
         ON CONFLICT(key) DO NOTHING",
    )?;
    let mut unit = db.prepare("SELECT unit FROM metric_definitions WHERE key=?")?;
    for m in metrics {
        if add.execute(params![m.key, m.unit, m.cs, m.en, m.digits as i64])? == 0 {
            let stored: String = unit.query_row([m.key], |r| r.get(0))?;
            ensure!(
                stored == m.unit,
                "Neshoda jednotek / Unit mismatch ({})",
                m.key
            );
        }
    }
    Ok(())
}

pub fn insert(db: &mut Connection, data: &[Sample]) -> Result<usize> {
    let tx = db.transaction()?;
    let mut count = 0;
    {
        let mut stmt = tx.prepare_cached(
            "INSERT INTO samples(key,ts,source,step,value) VALUES(?,?,?,?,?)
            ON CONFLICT(key,ts,source) DO UPDATE SET step=excluded.step,value=excluded.value
            WHERE excluded.step < samples.step OR
             (excluded.step = samples.step AND excluded.value <> samples.value)",
        )?;
        for s in data {
            count += stmt.execute(params![s.key, s.ts, s.source, s.step, s.value])?;
        }
    }
    tx.commit()?;
    Ok(count)
}

#[derive(Default)]
pub struct View {
    pub latest: BTreeMap<&'static str, Sample>,
    archived: Vec<ArchivedMetric>,
    pub chart: Series,
    pub query: Query,
    pub first: i64,
    pub last_local: i64,
}

struct ArchivedMetric {
    key: String,
    unit: String,
    cs: String,
    en: String,
    digits: usize,
    last: i64,
}

impl View {
    // Active metrics retain their Overview indexes. Only History lists retired ones.
    pub fn metric(&self, index: usize) -> Option<Metric<'_>> {
        if let Some(m) = METRICS.get(index) {
            return Some(*m);
        }
        let m = self.archived.get(index - METRICS.len())?;
        Some(Metric {
            key: &m.key,
            unit: &m.unit,
            cs: &m.cs,
            en: &m.en,
            digits: m.digits,
            cloud: "",
        })
    }

    pub fn archived(&self) -> impl Iterator<Item = (usize, Metric<'_>, i64)> {
        self.archived.iter().enumerate().map(|(i, m)| {
            let index = METRICS.len() + i;
            (index, self.metric(index).unwrap(), m.last)
        })
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct Query {
    pub metric: usize,
    pub span: i64,
    pub end: i64,
}

// The metric belongs to the series, including when its key comes from SQLite.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub ts: i64,
    pub source: i64,
    pub step: i64,
    pub value: f64,
}
impl Point {
    pub(crate) fn sample(self, key: &'static str) -> Sample {
        let Self {
            ts,
            source,
            step,
            value,
        } = self;
        Sample {
            key,
            ts,
            source,
            step,
            value,
        }
    }
}

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Point> {
    Ok(Point {
        ts: r.get(0)?,
        source: r.get(1)?,
        step: r.get(2)?,
        value: r.get(3)?,
    })
}

// Select per measurement, never per packet. A missing channel can be recovered
// even when a different sensor was reporting continuously.
fn best(mut points: Vec<Point>) -> Vec<Point> {
    let mut occupied = HashSet::new();
    let mut minutes = HashSet::new();
    points.sort_by_key(|s| (s.step, s.source));
    points.retain(|p| {
        if p.step == 0 {
            minutes.insert(p.ts / 60);
            return true;
        }
        let bin = p.ts / p.step;
        if !occupied.insert((bin, p.step)) {
            return false;
        }
        let start = bin * p.step / 60;
        let width = (p.step / 60).max(1);
        // Keep a sparse coarse observation unless most of its bucket already
        // has finer coverage. Never add those estimates to a rain counter.
        if (start..start + width)
            .filter(|m| minutes.contains(m))
            .count() as i64
            * 2
            >= width
        {
            return false;
        }
        minutes.extend(start..start + width);
        true
    });
    points.sort_by_key(|s| s.ts);
    points.dedup_by_key(|s| s.ts);
    points
}

#[derive(Default)]
pub struct Series {
    pub points: Vec<Point>,
    // Start of each continuous segment, followed by the end of the series.
    boundaries: Vec<usize>,
}

impl Series {
    pub fn segments(&self) -> impl Iterator<Item = &[Point]> {
        self.boundaries.windows(2).map(|w| &self.points[w[0]..w[1]])
    }

    // Keep real extrema and the ends of each pixel bucket, even in a year view.
    fn append_bucket(&mut self, chunk: &[Point]) {
        let keep = (chunk.len() > 4).then(|| {
            let low = chunk
                .iter()
                .min_by(|a, b| a.value.total_cmp(&b.value))
                .unwrap();
            let high = chunk
                .iter()
                .max_by(|a, b| a.value.total_cmp(&b.value))
                .unwrap();
            [chunk[0].ts, low.ts, high.ts, chunk[chunk.len() - 1].ts]
        });

        // Check the original intervals, including across buckets and UTC days.
        // A gap on a skipped reading still breaks the line at the next kept one.
        let mut previous = self.points.last().copied();
        let mut new_segment = previous.is_none();
        for &p in chunk {
            if let Some(a) = previous {
                new_segment |= p.ts - a.ts > 2 * a.step.max(p.step).max(60);
            }
            previous = Some(p);
            if keep.is_some_and(|times| !times.contains(&p.ts)) {
                continue;
            }
            if new_segment {
                self.boundaries.push(self.points.len());
                new_segment = false;
            }
            self.points.push(p);
        }
    }
}

fn series(db: &Connection, key: &str, start: i64, end: i64) -> Result<Series> {
    let mut stmt=db.prepare_cached("SELECT ts,source,step,value FROM samples WHERE key=? AND ts BETWEEN ? AND ? ORDER BY ts,source")?;
    let rows = stmt.query_map(params![key, start, end], row)?;
    let mut batch = vec![];
    let mut out = Series::default();
    let mut day = -1;
    let bucket = ((end - start) / 1500).max(1);
    let mut flush = |batch: &mut Vec<Point>| {
        let selected = best(std::mem::take(batch));
        for chunk in selected.chunk_by(|a, b| a.ts / bucket == b.ts / bucket) {
            out.append_bucket(chunk);
        }
    };
    for p in rows {
        let p = p?;
        if p.ts / DAY != day {
            flush(&mut batch);
            day = p.ts / DAY;
        }
        batch.push(p);
    }
    flush(&mut batch);
    out.boundaries.push(out.points.len());
    Ok(out)
}

pub fn view(db: &Connection, query: Query, at: i64) -> Result<View> {
    let mut v = View {
        query,
        first: at,
        ..Default::default()
    };
    v.last_local = db.query_row(
        "SELECT coalesce(max(ts),0) FROM samples WHERE source=0",
        [],
        |r| r.get(0),
    )?;
    let mut last = db.prepare_cached(
        "SELECT ts,source,step,value FROM samples WHERE key=? AND ts<=? ORDER BY ts DESC",
    )?;
    for m in METRICS {
        let mut rows = last.query_map(params![m.key, at + 300], row)?;
        let Some(p) = rows.next().transpose()? else {
            continue;
        };
        v.first = v.first.min(db.query_row(
            "SELECT min(ts) FROM samples WHERE key=?",
            [m.key],
            |r| r.get(0),
        )?);
        // A live reading already has the finest resolution. For interval data,
        // resolve overlaps on the last UTC day in the same order as History.
        let latest = if p.step == 0 {
            p
        } else {
            let mut day = vec![p];
            for sample in rows {
                let sample = sample?;
                if sample.ts / DAY != p.ts / DAY {
                    break;
                }
                day.push(sample);
            }
            day.reverse();
            best(day).pop().unwrap()
        };
        v.latest.insert(m.key, latest.sample(m.key));
    }
    let mut definitions =
        db.prepare_cached("SELECT key,unit,cs,en,digits FROM metric_definitions ORDER BY key")?;
    let mut rows = definitions.query([])?;
    let mut range = db.prepare_cached(
        "SELECT (SELECT min(ts) FROM samples WHERE key=?1), (SELECT max(ts) FROM samples WHERE key=?1)",
    )?;
    while let Some(r) = rows.next()? {
        let key: String = r.get(0)?;
        if METRICS.iter().any(|m| m.key == key) {
            continue;
        }
        let (Some(first), Some(last)) = range.query_row([&key], |r| {
            Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<i64>>(1)?))
        })?
        else {
            continue;
        };
        v.first = v.first.min(first);
        v.archived.push(ArchivedMetric {
            key,
            unit: r.get(1)?,
            cs: r.get(2)?,
            en: r.get(3)?,
            digits: r.get::<_, i64>(4)?.clamp(0, 12) as usize,
            last,
        });
    }
    let end = if query.end == 0 { at } else { query.end };
    let start = if query.span == 0 {
        v.first.min(end - 3600)
    } else {
        end - query.span
    };
    if let Some(m) = v.metric(query.metric) {
        v.chart = series(db, m.key, start, end)?;
    }
    Ok(v)
}

// Only compact complete UTC days. Keep an actual sample with its time and
// source. Never average compass bearings or add cumulative rainfall counters.
pub fn compact(db: &mut Connection, at: i64) -> Result<usize> {
    let cutoff = (at / DAY - 365) * DAY;
    let tx = db.transaction()?;
    let count = tx.execute(
        "DELETE FROM samples WHERE (key,ts,source) IN (
        SELECT key,ts,source FROM (
            SELECT key,ts,source,row_number() OVER (
                PARTITION BY key,source,ts/300
                ORDER BY CASE WHEN key='windgustmph' THEN value END DESC,ts DESC
            ) AS position FROM samples WHERE ts<? AND step<=300
        ) WHERE position>1
    )",
        [cutoff],
    )?;
    tx.execute(
        "UPDATE samples SET step=300 WHERE step<300 AND ts<?",
        [cutoff],
    )?;
    tx.commit()?;
    Ok(count)
}

pub fn seed(db: &mut Connection, at: i64) -> Result<()> {
    let mut data = vec![];
    for i in 0..=7 * 24 * 12 {
        let ts = at - i * 300;
        if (120..128).contains(&i) {
            continue;
        }
        let h = ((ts + 3600) % DAY) as f64 / 3600.;
        let wave = ((h - 9.) * std::f64::consts::TAU / 24.).sin();
        let sun = wave.max(0.);
        let ripple = (i as f64 * 0.43).cos() + (i as f64 * 0.14).sin();
        let t = 16. + 6. * wave + 0.32 * ripple;
        let w = 10. + 3. * ripple + 2. * wave;
        let vals = [
            ("tempf", t),
            ("humidity", 65. - 20. * wave + 2. * ripple),
            ("windspeedmph", w),
            ("windgustmph", w * 1.6),
            ("winddir", (235. + 40. * ripple) % 360.),
            ("baromrelin", 1015. + 2. * wave + 0.3 * ripple),
            ("dailyrainin", if h < 6. { 0. } else { 2.8 }),
            ("rainratein", if (5.8..6.3).contains(&h) { 5.6 } else { 0. }),
            ("solarradiation", sun * 630.),
            ("uv", sun * 5.),
            ("tempinf", 22. + wave),
            ("humidityin", 48. - 4. * wave),
            ("feelslike", t - 0.8),
            ("dewpoint", t - 7.),
            ("vpd", 0.9 + wave * 0.4),
            ("apptemp", t - 0.3),
            ("windchill", t),
            ("baromabsin", 971. + wave),
            ("maxdailygust", 32.),
            ("winddir_avg10m", 240.),
            ("eventrainin", 2.8),
            ("hourlyrainin", 0.),
            ("rain24hin", 2.8),
            ("weeklyrainin", 8.4),
            ("monthlyrainin", 26.),
            ("yearlyrainin", 550.),
            ("totalrainin", 572.),
            ("indewpoint", 11.),
            ("infeelslike", 22.),
            ("inapptemp", 22.),
            ("wh65batt", 0.),
        ];
        for (key, value) in vals {
            if !METRICS.iter().any(|m| m.key == key) {
                continue;
            }
            data.push(Sample {
                key,
                ts,
                value,
                source: if i < 64 {
                    LAN
                } else if i < 196 {
                    SD
                } else {
                    CLOUD
                },
                step: 300,
            });
        }
    }
    insert(db, &data)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retired_metric_keeps_its_definition_and_history_across_upgrades() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("archive");
        init(&path)?;
        let extra = Metric {
            key: "test_temperature",
            cs: "Testovací teplota",
            en: "Test temperature",
            unit: "°C",
            digits: 2,
            cloud: "",
        };
        let reading = Sample {
            key: extra.key,
            ts: 600,
            source: SD,
            step: 60,
            value: -7.25,
        };
        {
            let mut conn = open(&path)?;
            register_metrics(&conn, &[extra])?;
            assert_eq!(insert(&mut conn, &[reading])?, 1);
        }
        // Simulate the next app no longer knowing how to acquire this sensor.
        init(&path)?;
        let conn = open(&path)?;
        let current = view(&conn, Query::default(), DAY)?;
        assert!(current.latest.is_empty());
        let (index, m, last) = current.archived().next().unwrap();
        assert_eq!((m.name(Lang::Cs), m.name(Lang::En)), (extra.cs, extra.en));
        assert_eq!(
            (m.key, m.unit, m.digits, last),
            (extra.key, extra.unit, 2, 600)
        );
        let history = view(
            &conn,
            Query {
                metric: index,
                ..Default::default()
            },
            DAY,
        )?;
        assert_eq!(history.chart.points[0].sample(extra.key), reading);
        assert!(
            register_metrics(
                &conn,
                &[Metric {
                    unit: "°F",
                    ..extra
                }]
            )
            .is_err()
        );
        register_metrics(&conn, &[extra])?;
        assert_eq!(schema(&conn)?, SCHEMA);
        Ok(())
    }

    #[test]
    fn failed_upgrade_is_atomic_and_newer_archives_are_left_alone() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("archive");
        let db = Connection::open(&path)?;
        db.execute_batch("CREATE TABLE metric_definitions(unexpected TEXT)")?;
        assert!(init(&path).is_err());
        assert_eq!(schema(&db)?, 0);
        assert!(!db.table_exists(None, "samples")?);
        db.execute_batch("DROP TABLE metric_definitions")?;
        db.pragma_update(None, "user_version", SCHEMA + 1)?;
        assert!(open(&path).is_err());
        assert!(init(&path).is_err());
        assert!(!db.table_exists(None, "samples")?);
        let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        assert_eq!(version, SCHEMA + 1);
        Ok(())
    }

    #[test]
    fn archive_connects_mixed_readings_until_a_time_gap() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("test.db");
        init(&path)?;
        let mut db = open(&path)?;
        let reading = |ts, source, step| Sample {
            key: "tempf",
            ts,
            source,
            step,
            value: 10.,
        };
        let data = [
            reading(300, CLOUD, 300),
            reading(600, SD, 60),
            reading(660, LAN, 0),
            reading(900, SD, 300),
            reading(1200, CLOUD, 300),
            reading(2400, LAN, 0),
        ];
        insert(&mut db, &data)?;
        let view = view(
            &db,
            Query {
                span: DAY,
                ..Query::default()
            },
            2400,
        )?;
        let parts: Vec<Vec<_>> = view
            .chart
            .segments()
            .map(|s| s.iter().map(|p| p.sample("tempf")).collect())
            .collect();
        assert_eq!(parts, [&data[..5], &data[5..]]);
        assert_eq!(view.latest["tempf"], data[5]);
        Ok(())
    }

    #[test]
    fn overview_matches_history_for_overlapping_intervals() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("test.db");
        init(&path)?;
        let mut db = open(&path)?;
        let fine = Sample {
            key: "tempf",
            ts: 600,
            source: LAN,
            step: 0,
            value: 11.,
        };
        let coarse = Sample {
            ts: 630,
            source: SD,
            step: 60,
            value: 12.,
            ..fine
        };
        insert(&mut db, &[fine, coarse])?;
        let view = view(&db, Query::default(), 2 * DAY)?;
        assert_eq!(view.latest["tempf"], fine);
        assert_eq!(view.chart.points.len(), 1);
        assert_eq!(view.chart.points[0].sample("tempf"), fine);
        Ok(())
    }

    #[test]
    fn long_ranges_keep_gaps_and_extrema_inside_a_display_bucket() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("test.db");
        init(&path)?;
        let mut db = open(&path)?;
        // Both runs fit in one bucket. The first reading after the outage
        // is omitted, and the continuous run spans several recording intervals.
        let data = [
            (0, 3.),
            (60, 5.),
            (120, 2.),
            (180, 3.),
            (240, 4.),
            (300, 1.),
            (3000, 6.),
            (3060, 9.),
            (3120, 8.),
        ]
        .map(|(ts, value)| Sample {
            key: "tempf",
            source: LAN,
            step: 0,
            ts,
            value,
        });
        insert(&mut db, &data)?;
        let chart = series(&db, "tempf", 0, 365 * DAY)?;
        let parts: Vec<Vec<_>> = chart
            .segments()
            .map(|s| s.iter().map(|p| p.sample("tempf")).collect())
            .collect();
        assert_eq!(parts, [&[data[0], data[5]][..], &data[7..]]);
        Ok(())
    }

    #[test]
    fn precedence_and_compaction() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("test.db");
        init(&path)?;
        let mut db = open(&path)?;
        let local = Sample {
            key: "tempf",
            ts: 300,
            value: 5.,
            step: 0,
            source: LAN,
        };
        let set = [
            local,
            Sample {
                ts: 316,
                value: 7.,
                ..local
            },
            Sample {
                ts: 360,
                value: 9.,
                source: SD,
                step: 60,
                ..local
            },
            Sample {
                source: CLOUD,
                step: 300,
                value: 11.,
                ..local
            },
            Sample {
                ts: 600,
                source: CLOUD,
                step: 300,
                ..local
            },
        ];
        assert_eq!(insert(&mut db, &set)?, 5);
        assert_eq!(insert(&mut db, &set)?, 0);
        assert_eq!(series(&db, "tempf", 0, 1200)?.points.len(), 4);
        assert_eq!(
            insert(
                &mut db,
                &[Sample {
                    value: 3.,
                    ..set[4]
                }]
            )?,
            1
        );
        assert_eq!(
            series(&db, "tempf", 0, 1200)?.points.last().unwrap().value,
            3.
        );
        assert_eq!(compact(&mut db, DAY * 365)?, 0);
        assert_eq!(compact(&mut db, DAY * 367)?, 1);
        assert_eq!(compact(&mut db, DAY * 367)?, 0);
        assert_eq!(series(&db, "tempf", 0, 1200)?.points[0].value, 7.);
        Ok(())
    }
}
