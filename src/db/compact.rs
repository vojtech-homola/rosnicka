//! Keep actual observations. Never change timestamps, source or original resolution.
use super::{Connection, DAY, MAX_GAP, Point, Result, ensure, params, row};
use crate::weather::LOCAL_TZ;
use chrono::{NaiveDate, TimeZone};

pub fn latest_day(at: i64) -> Result<NaiveDate> {
    LOCAL_TZ
        .timestamp_opt(at - 365 * DAY, 0)
        .single()
        .and_then(|d| d.date_naive().pred_opt())
        .ok_or_else(|| anyhow::anyhow!("Invalid archive date"))
}

// The mandatory points divide each run into smaller stretches. Before crossing
// 330 seconds, retain the furthest reachable real point. A pre-existing gap
// keeps both its edges so cleanup cannot widen it.
pub(super) fn bridges(points: &[Point], keep: &mut [bool]) {
    let mut last = 0;
    for i in 1..points.len() {
        if points[i].ts - points[last].ts > MAX_GAP {
            keep[i - 1] = true;
            last = i - 1;
            if points[i].ts - points[last].ts > MAX_GAP {
                keep[i] = true;
            }
        }
        if keep[i] {
            last = i;
        }
    }
}

fn retention(points: &[Point], gust: bool) -> Vec<bool> {
    let mut keep = vec![false; points.len()];
    if !points.is_empty() {
        keep[0] = true;
        keep[points.len() - 1] = true;
    }
    let mut start = 0;
    for group in points.chunk_by(|a, b| a.ts / 300 == b.ts / 300) {
        let winner = if gust {
            group
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.value.total_cmp(&b.1.value))
                .unwrap()
                .0
        } else {
            group.len() - 1
        };
        keep[start + winner] = true;
        start += group.len();
    }
    bridges(points, &mut keep);
    keep
}

pub fn compact(db: &mut Connection, at: i64, through: NaiveDate) -> Result<usize> {
    ensure!(
        through <= latest_day(at)?,
        "Datum je příliš nové / Date too recent"
    );
    let end = through
        .succ_opt()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .and_then(|d| LOCAL_TZ.from_local_datetime(&d).single())
        .ok_or_else(|| anyhow::anyhow!("Invalid archive date"))?
        .timestamp();
    ensure!(end <= at - 365 * DAY, "Date too recent");
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut count = 0;
    {
        // Bound memory to one UTC day per measurement. Keeping the edges of
        // each source also preserves coverage where sources alternate.
        let mut keys = tx.prepare("SELECT key,min(ts) FROM samples WHERE ts<? GROUP BY key")?;
        let keys = keys
            .query_map([end], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut read = tx.prepare("SELECT ts,source,step,value FROM samples WHERE key=? AND ts>=? AND ts<? AND step<=? ORDER BY ts,source")?;
        let mut remove = tx.prepare("DELETE FROM samples WHERE key=? AND ts=? AND source=?")?;
        for (key, first) in keys {
            let mut from = first;
            while from < end {
                let until = ((from.div_euclid(DAY) + 1) * DAY).min(end);
                let mut sources = std::collections::BTreeMap::<i64, Vec<Point>>::new();
                for point in read.query_map(params![key, from, until, MAX_GAP], row)? {
                    let p = point?;
                    sources.entry(p.source).or_default().push(p);
                }
                for points in sources.values() {
                    let keep = retention(points, key == "windgustmph");
                    for (p, retain) in points.iter().zip(keep) {
                        if !retain {
                            count += remove.execute(params![key, p.ts, p.source])?;
                        }
                    }
                }
                from = until;
            }
        }
    }
    tx.commit()?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        db,
        weather::{LAN, SD, Sample},
    };

    #[test]
    fn keeps_peaks_and_real_bridges_without_widening_outages() {
        for step in [10, 60, 90, 120, 180, 240, 299, 300, 330, 331] {
            let points: Vec<_> = (0..100)
                .map(|i| Point {
                    ts: i * step + if i >= 50 { 900 } else { 0 },
                    source: LAN,
                    step: 0,
                    value: (i * 37 % 91) as f64,
                })
                .collect();
            for gust in [false, true] {
                let keep = retention(&points, gust);
                let retained: Vec<_> = points
                    .iter()
                    .zip(keep)
                    .filter_map(|(p, k)| k.then_some(*p))
                    .collect();
                let holes = |p: &[Point]| {
                    p.windows(2)
                        .filter(|pair| pair[1].ts - pair[0].ts > MAX_GAP)
                        .map(|pair| (pair[0].ts, pair[1].ts))
                        .collect::<Vec<_>>()
                };
                assert_eq!(holes(&points), holes(&retained));
                assert!(retention(&retained, gust).iter().all(|k| *k));
                if gust {
                    for group in points.chunk_by(|a, b| a.ts / 300 == b.ts / 300) {
                        let peak = group
                            .iter()
                            .max_by(|a, b| a.value.total_cmp(&b.value))
                            .unwrap();
                        assert!(retained.contains(peak));
                    }
                }
            }
        }
    }

    #[test]
    fn cutoff_is_inclusive_prague_date_and_protects_recent_data() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        db::migrate(&mut db)?;
        let day: NaiveDate = "2024-03-31".parse()?;
        let edge = LOCAL_TZ
            .with_ymd_and_hms(2024, 4, 1, 0, 0, 0)
            .unwrap()
            .timestamp();
        let data: Vec<_> = (-30..30)
            .map(|i| Sample {
                key: "tempf",
                ts: edge + i * 30,
                source: SD,
                step: 30,
                value: 0.,
            })
            .collect();
        db::insert(&mut db, &data)?;
        assert!(compact(&mut db, edge + 365 * DAY - 1, day).is_err());
        assert!(compact(&mut db, edge + 366 * DAY, day)? > 0);
        assert_eq!(compact(&mut db, edge + 366 * DAY, day)?, 0);
        let count: i64 = db.query_row(
            "SELECT count(*) FROM samples WHERE ts>=? AND step=30",
            [edge],
            |r| r.get(0),
        )?;
        assert_eq!(count, 30);
        Ok(())
    }
}
