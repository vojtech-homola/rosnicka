use crate::weather::*;
use anyhow::Result;
use rusqlite::{Connection, params};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

pub const DAY: i64 = 86400;

pub fn open(path: &Path) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(std::time::Duration::from_secs(10))?;
    Ok(db)
}

pub fn init(path: &Path) -> Result<()> {
    open(path)?.execute_batch(
        "
        PRAGMA journal_mode=WAL;
        CREATE TABLE IF NOT EXISTS samples(
            key TEXT NOT NULL, ts INTEGER NOT NULL, source INTEGER NOT NULL,
            step INTEGER NOT NULL, value REAL NOT NULL,
            PRIMARY KEY(key,ts,source)
        ) WITHOUT ROWID;
        CREATE INDEX IF NOT EXISTS last_local ON samples(ts DESC) WHERE source=0;
        CREATE TABLE IF NOT EXISTS fetched(
            station TEXT, day INTEGER, through INTEGER NOT NULL, step INTEGER NOT NULL, checked INTEGER NOT NULL, PRIMARY KEY(station,day)
        );
    ",
    )?;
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
    pub recent: BTreeMap<&'static str, Vec<Sample>>,
    pub chart: Vec<Sample>,
    pub query: Query,
    pub first: i64,
    pub last_local: i64,
}
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct Query {
    pub metric: usize,
    pub span: i64,
    pub end: i64,
}

fn row(key: &'static str, r: &rusqlite::Row<'_>) -> rusqlite::Result<Sample> {
    Ok(Sample {
        key,
        ts: r.get(0)?,
        source: r.get(1)?,
        step: r.get(2)?,
        value: r.get(3)?,
    })
}

// Select per measurement, never per packet. A missing channel can be recovered
// even when a different sensor was reporting continuously.
fn best(mut points: Vec<Sample>) -> Vec<Sample> {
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

fn series(db: &Connection, key: &'static str, start: i64, end: i64) -> Result<Vec<Sample>> {
    let mut stmt=db.prepare_cached("SELECT ts,source,step,value FROM samples WHERE key=? AND ts BETWEEN ? AND ? ORDER BY ts,source")?;
    let rows = stmt.query_map(params![key, start, end], |r| row(key, r))?;
    let mut batch = vec![];
    let mut out = vec![];
    let mut day = -1;
    let bucket = ((end - start) / 1500).max(1);
    // Keep real extrema and the ends of each pixel bucket, even in a year view.
    let mut flush = |batch: &mut Vec<Sample>| {
        let selected = best(std::mem::take(batch));
        for chunk in selected.chunk_by(|a, b| a.ts / bucket == b.ts / bucket) {
            if chunk.len() <= 4 {
                out.extend_from_slice(chunk);
                continue;
            }
            let mut keep = [
                chunk[0],
                *chunk
                    .iter()
                    .min_by(|a, b| a.value.total_cmp(&b.value))
                    .unwrap(),
                *chunk
                    .iter()
                    .max_by(|a, b| a.value.total_cmp(&b.value))
                    .unwrap(),
                chunk[chunk.len() - 1],
            ];
            keep.sort_by_key(|p| p.ts);
            out.extend(keep);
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
    out.dedup_by_key(|p| p.ts);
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
        "SELECT ts,source,step,value FROM samples WHERE key=? ORDER BY ts DESC LIMIT 1",
    )?;
    for m in METRICS {
        let mut rows = last.query_map([m.key], |r| row(m.key, r))?;
        let Some(p) = rows.next().transpose()? else {
            continue;
        };
        v.first = v.first.min(db.query_row(
            "SELECT min(ts) FROM samples WHERE key=?",
            [m.key],
            |r| r.get(0),
        )?);
        let recent = series(db, m.key, at - DAY, at + 300)?;
        v.latest.insert(m.key, recent.last().copied().unwrap_or(p));
        v.recent.insert(m.key, recent);
    }
    let end = if query.end == 0 { at } else { query.end };
    let start = if query.span == 0 {
        v.first.min(end - 3600)
    } else {
        end - query.span
    };
    v.chart = series(db, METRICS[query.metric].key, start, end)?;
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
            t,
            65. - 20. * wave + 2. * ripple,
            w,
            w * 1.6,
            (235. + 40. * ripple) % 360.,
            1015. + 2. * wave + 0.3 * ripple,
            if h < 6. { 0. } else { 2.8 },
            if (5.8..6.3).contains(&h) { 5.6 } else { 0. },
            sun * 630.,
            sun * 5.,
            22. + wave,
            48. - 4. * wave,
            t - 0.8,
            t - 7.,
            0.9 + wave * 0.4,
            t - 0.3,
            t,
            971. + wave,
            32.,
            240.,
            2.8,
            0.,
            2.8,
            8.4,
            26.,
            550.,
            572.,
            11.,
            22.,
            22.,
            0.,
        ];
        for (m, value) in METRICS.iter().zip(vals) {
            data.push(Sample {
                key: m.key,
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
        assert_eq!(series(&db, "tempf", 0, 1200)?.len(), 4);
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
        assert_eq!(series(&db, "tempf", 0, 1200)?.last().unwrap().value, 3.);
        assert_eq!(compact(&mut db, DAY * 365)?, 0);
        assert_eq!(compact(&mut db, DAY * 367)?, 1);
        assert_eq!(compact(&mut db, DAY * 367)?, 0);
        assert_eq!(series(&db, "tempf", 0, 1200)?[0].value, 7.);
        Ok(())
    }
}
