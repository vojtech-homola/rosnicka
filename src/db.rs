mod compact;
use crate::weather::*;
use anyhow::{Result, ensure};
pub use compact::{compact, latest_day};
use rusqlite::{Connection, params};
use std::collections::{BTreeMap, HashMap, HashSet};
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
    configure(&db)?;
    schema(&db)?;
    Ok(db)
}

pub fn init(path: &Path) -> Result<()> {
    let mut db = Connection::open(path)?;
    configure(&db)?;
    migrate(&mut db)
}

// Unlike WAL mode, synchronous is local to each connection. Set it before
// reading the schema, including on connections that may recover a journal.
fn configure(db: &Connection) -> Result<()> {
    db.busy_timeout(std::time::Duration::from_secs(10))?;
    db.pragma_update(None, "synchronous", "FULL")?;
    #[cfg(target_os = "macos")]
    db.pragma_update(None, "fullfsync", true)?;
    Ok(())
}

pub fn check(db: &Connection) -> Result<()> {
    let result: String = db.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
    ensure!(
        result == "ok",
        "Chyba integrity databáze / Database integrity error. {result}"
    );
    Ok(())
}

pub fn migrate(db: &mut Connection) -> Result<()> {
    schema(db)?;
    let mode: String = db.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get(0))?;
    ensure!(
        mode == "wal" || (mode == "memory" && db.path().is_none_or(str::is_empty)),
        "Režim WAL není dostupný / WAL unavailable"
    );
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
        "CREATE TABLE IF NOT EXISTS prefs(id INTEGER PRIMARY KEY, json TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS history_requests(
             station TEXT NOT NULL, start INTEGER NOT NULL, until INTEGER NOT NULL,
             step INTEGER NOT NULL, checked INTEGER NOT NULL, recovered INTEGER,
             PRIMARY KEY(station,start,until,step)
         ) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS history_failures(
             station TEXT NOT NULL, start INTEGER NOT NULL, until INTEGER NOT NULL,
             step INTEGER NOT NULL, retry_after INTEGER NOT NULL,
             PRIMARY KEY(station,start,until,step)
         ) WITHOUT ROWID;",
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
    let count = insert_rows(&tx, data)?;
    tx.commit()?;
    Ok(count)
}

pub(crate) fn insert_rows(tx: &rusqlite::Transaction<'_>, data: &[Sample]) -> Result<usize> {
    let mut count = 0;
    {
        // An isolated SD row has unknown cadence. It must not replace a
        // measured interval, and reimporting a longer file can improve it.
        let mut stmt = tx.prepare_cached(
            "INSERT INTO samples(key,ts,source,step,value) VALUES(?,?,?,?,?)
            ON CONFLICT(key,ts,source) DO UPDATE SET step=excluded.step,value=excluded.value
            WHERE (excluded.step = samples.step AND excluded.value <> samples.value) OR
              CASE WHEN excluded.source = ?6 AND (excluded.step = 0 OR samples.step = 0)
                   THEN excluded.step > samples.step
                   ELSE excluded.step < samples.step END",
        )?;
        for s in data {
            count += stmt.execute(params![s.key, s.ts, s.source, s.step, s.value, SD])?;
        }
    }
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
    // Small drift in an SD logger's five-minute cadence should not give the
    // cloud priority. Keep the actual interval for display and export.
    fn priority(self) -> (i64, i64) {
        if self.source == SD && (300..=MAX_GAP).contains(&self.step) {
            (300, SD)
        } else {
            (self.step, self.source)
        }
    }

    // A regularly sampled coarse series can still form a line. The stricter
    // coverage and cleanup threshold remains independent of chart rendering.
    fn gap_to(self, next: Point) -> bool {
        let cadence = if self.source == next.source {
            self.step.min(next.step)
        } else {
            0
        };
        next.ts - self.ts > MAX_GAP.max(cadence.saturating_add(30))
    }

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
fn best(mut points: Vec<Point>, previous: Option<Point>, next: Option<Point>) -> Vec<Point> {
    struct Slot {
        priority: (i64, i64),
        live: bool,
        sd_count: usize,
    }
    // Prefer detail on matching timestamps. Keep irregular observations from
    // the same source, even if they land inside a single nominal interval.
    points.sort_by_key(|s| (s.ts, s.priority()));
    points.dedup_by_key(|s| s.ts);
    let mut live_minutes = HashSet::new();
    let mut slots = HashMap::new();
    for p in &points {
        let priority = p.priority();
        let slot = slots.entry(p.ts / 300).or_insert(Slot {
            priority,
            live: false,
            sd_count: 0,
        });
        slot.priority = slot.priority.min(priority);
        if p.source == LAN {
            live_minutes.insert(p.ts / 60);
            slot.live = true;
        } else if p.source == SD {
            slot.sd_count += 1;
        }
    }
    let live = |id| slots.get(&id).is_some_and(|s| s.live);
    let mut keep: Vec<_> = points
        .iter()
        .map(|p| {
            let id = p.ts / 300;
            let slot = &slots[&id];
            match p.source {
                LAN => true,
                SD => {
                    let sparse =
                        p.step >= 300 || (slot.sd_count == 1 && live(id - 1) && live(id + 1));
                    !(live_minutes.contains(&(p.ts / 60))
                        || (sparse && slot.live)
                        || slot.priority.1 == CLOUD)
                }
                _ => {
                    if slot.priority.1 != CLOUD {
                        return false;
                    }
                    // Evaluate a cloud aggregate in five-minute units, even
                    // after cleanup has reduced a formerly dense LAN series.
                    let width = (p.step / 300).clamp(1, 288);
                    let start = id / width * width;
                    let covered = (start..start + width)
                        .filter_map(|m| slots.get(&m))
                        .filter(|s| s.priority < (p.step, CLOUD))
                        .map(|s| s.priority.0.max(300))
                        .sum::<i64>();
                    covered * 2 < width * 300
                }
            }
        })
        .collect();
    // Two local readings 302 seconds apart can straddle a whole five-minute
    // slot (e.g. 12:04:59 and 12:10:01). No extra cloud point is needed.
    let mut left = previous.filter(|p| p.source != CLOUD);
    let mut from = 0;
    for (i, p) in points.iter().chain(next.as_ref()).enumerate() {
        if p.source == CLOUD || keep.get(i) == Some(&false) {
            continue;
        }
        if left.is_some_and(|a| p.ts - a.ts <= MAX_GAP) {
            keep[from..i].fill(false);
        }
        from = i + 1;
        left = Some(*p);
    }
    // Only reintroduce a suppressed day-edge observation if the adjoining
    // batch would otherwise lose continuity or widen an existing outage.
    if let Some(prev) = previous
        && let Some(i) = keep.iter().position(|k| *k)
        && prev.gap_to(points[i])
    {
        keep[0] = true;
    }
    if let Some(next) = next
        && let Some(i) = keep.iter().rposition(|k| *k)
        && points[i].gap_to(next)
    {
        *keep.last_mut().unwrap() = true;
    }
    let mut last: Option<usize> = None;
    for i in 0..keep.len() {
        if !keep[i] {
            continue;
        }
        if let Some(j) = last
            && i > j + 1
            && points[j].gap_to(points[i])
        {
            compact::bridges(&points[j..=i], &mut keep[j..=i]);
        }
        last = Some(i);
    }
    points
        .into_iter()
        .zip(keep)
        .filter_map(|(p, k)| k.then_some(p))
        .collect()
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
                new_segment |= a.gap_to(p);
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
    let mut flush = |batch: &mut Vec<Point>, next| {
        let selected = best(std::mem::take(batch), out.points.last().copied(), next);
        for chunk in selected.chunk_by(|a, b| a.ts / bucket == b.ts / bucket) {
            out.append_bucket(chunk);
        }
    };
    for p in rows {
        let p = p?;
        if p.ts / DAY != day {
            flush(&mut batch, Some(p));
            day = p.ts / DAY;
        }
        batch.push(p);
    }
    flush(&mut batch, None);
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
        let latest = if p.source == LAN && p.step == 0 {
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
            best(day, None, None).pop().unwrap()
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
    fn isolated_sd_rows_never_override_live_or_better_sd_detail() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        migrate(&mut db)?;
        let live = Sample {
            key: "tempf",
            ts: 600,
            source: LAN,
            step: 0,
            value: 10.,
        };
        let isolated = Sample {
            ts: 630,
            source: SD,
            value: 11.,
            ..live
        };
        let timed = Sample {
            step: 60,
            ..isolated
        };
        insert(&mut db, &[live, isolated, Sample { source: SD, ..live }])?;
        let v = view(&db, Query::default(), DAY)?;
        assert_eq!(v.latest["tempf"], live);
        assert_eq!(v.chart.points.last().unwrap().sample("tempf"), live);
        assert_eq!(insert(&mut db, &[timed])?, 1);
        assert_eq!(insert(&mut db, &[isolated])?, 0);
        Ok(())
    }

    #[test]
    fn overlap_filter_keeps_bridges_within_and_across_days() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        migrate(&mut db)?;
        let points = [
            (DAY - 60, LAN, 0),
            (DAY - 10, SD, 60),
            (DAY + 320, LAN, 0),
            (DAY + 600, CLOUD, 300),
            (DAY + 720, LAN, 0),
            (DAY + 780, LAN, 0),
            (DAY + 840, LAN, 0),
        ]
        .map(|(ts, source, step)| Sample {
            key: "tempf",
            ts,
            source,
            step,
            value: 1.,
        });
        insert(&mut db, &points)?;
        let series = series(&db, "tempf", 0, DAY * 2)?;
        assert_eq!(series.segments().count(), 1);
        assert_eq!(series.points.len(), points.len());
        Ok(())
    }

    #[test]
    fn offset_cloud_buckets_do_not_reappear_at_midnight_or_after_cleanup() -> Result<()> {
        for (source, step, cloud_step) in [
            (SD, 300, 300),
            (SD, 300, 1800),
            (LAN, 60, 300),
            (LAN, 300, 300),
        ] {
            let mut db = Connection::open_in_memory()?;
            migrate(&mut db)?;
            let mut data = vec![];
            for ts in (0..2 * DAY).step_by(step) {
                data.push(Sample {
                    key: "tempf",
                    ts: ts + 35,
                    source,
                    step: if source == LAN { 0 } else { step as i64 },
                    value: 1.,
                });
                if ts % cloud_step == 0 {
                    data.push(Sample {
                        key: "tempf",
                        ts,
                        source: CLOUD,
                        step: cloud_step,
                        value: 2.,
                    });
                }
                if source == LAN && ts % 300 == 0 {
                    data.push(Sample {
                        key: "tempf",
                        ts: ts + 120,
                        source: SD,
                        step: 300,
                        value: 3.,
                    });
                }
            }
            insert(&mut db, &data)?;
            for pass in 0..2 {
                let chart = series(&db, "tempf", 0, 2 * DAY)?;
                assert!(
                    chart.points.iter().all(|p| p.source == source),
                    "{source} / {step} / {cloud_step} on pass {pass}"
                );
                assert_eq!(chart.segments().count(), 1);
                compact(&mut db, 400 * DAY, "1970-01-03".parse()?)?;
            }
        }
        Ok(())
    }

    #[test]
    fn sd_clock_drift_keeps_local_readings_and_their_exact_intervals() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        migrate(&mut db)?;
        let mut data = vec![];
        for ts in (0..=1800).step_by(300) {
            data.push(Sample {
                key: "tempf",
                ts,
                source: CLOUD,
                step: 300,
                value: 99.,
            });
        }
        let sd = [
            (0, 301),
            (301, 298),
            (599, 298),
            (901, 301),
            (1202, 301),
            (1503, 301),
            (1804, 301),
        ]
        .map(|(ts, step)| Sample {
            key: "tempf",
            ts,
            source: SD,
            step,
            value: 1.,
        });
        data.extend(sd);
        insert(&mut db, &data)?;
        let chart = series(&db, "tempf", 0, 2100)?;
        let shown = chart
            .points
            .iter()
            .map(|p| p.sample("tempf"))
            .collect::<Vec<_>>();
        assert_eq!(shown, sd);
        assert_eq!(chart.segments().count(), 1);
        Ok(())
    }

    #[test]
    fn slower_sd_readings_only_reappear_where_the_cloud_has_a_hole() -> Result<()> {
        for step in [360, 600, 900, 1800] {
            let mut db = Connection::open_in_memory()?;
            migrate(&mut db)?;
            let mut data = vec![];
            for ts in (0..2 * DAY).step_by(300) {
                data.push(Sample {
                    key: "tempf",
                    ts,
                    source: CLOUD,
                    step: 300,
                    value: 1.,
                });
            }
            for t in (0..2 * DAY).step_by(step) {
                data.push(Sample {
                    key: "tempf",
                    ts: t + 20,
                    source: SD,
                    step: step as i64,
                    value: 2.,
                });
            }
            insert(&mut db, &data)?;
            let full = view(&db, Query::default(), 2 * DAY)?;
            assert!(full.chart.points.iter().all(|p| p.source == CLOUD));
            assert_eq!(full.latest["tempf"].source, CLOUD);
            assert_eq!(full.chart.segments().count(), 1);
            db.execute(
                "DELETE FROM samples WHERE source=? AND ts=?",
                params![CLOUD, DAY],
            )?;
            let repaired = series(&db, "tempf", 0, 2 * DAY)?;
            let sd: Vec<_> = repaired.points.iter().filter(|p| p.source == SD).collect();
            assert_eq!(sd.len(), 1);
            assert_eq!(sd[0].ts, DAY + 20);
            assert_eq!(repaired.segments().count(), 1);
        }
        Ok(())
    }

    #[test]
    fn coarse_history_connects_regular_readings_and_breaks_at_missing_intervals() -> Result<()> {
        for (source, step) in [(SD, 600), (CLOUD, 1800), (CLOUD, 14400)] {
            let mut db = Connection::open_in_memory()?;
            migrate(&mut db)?;
            let data = (0..365 * DAY)
                .step_by(step)
                .map(|ts| Sample {
                    key: "tempf",
                    ts,
                    source,
                    step: step as i64,
                    value: 1.,
                })
                .collect::<Vec<_>>();
            insert(&mut db, &data)?;
            assert_eq!(series(&db, "tempf", 0, 365 * DAY)?.segments().count(), 1);
            db.execute("DELETE FROM samples WHERE ts=?", [120 * DAY])?;
            assert_eq!(series(&db, "tempf", 0, 365 * DAY)?.segments().count(), 2);
        }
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
        let through = "1970-01-01".parse()?;
        assert!(compact(&mut db, DAY * 365, through).is_err());
        // The first and last direct observations bound the run.
        assert_eq!(compact(&mut db, DAY * 367, through)?, 0);
        assert_eq!(compact(&mut db, DAY * 367, through)?, 0);
        assert_eq!(series(&db, "tempf", 0, 1200)?.points[1].value, 7.);
        Ok(())
    }
}
