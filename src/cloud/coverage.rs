//! Coverage belongs to actual observations. Successful requests only limit retries.
use super::Window;
use crate::{
    db::DAY,
    weather::{CLOUD, MAX_GAP, METRICS},
};
use anyhow::Result;
use rusqlite::{Connection, params};
use std::ops::Range;

pub const HORIZON: i64 = 730;
const LAG: i64 = 900;
const RETRY: i64 = 6 * 3600;
const BATCH_GAP: i64 = 30 * 60;

#[derive(Debug)]
pub struct Gap {
    /// Bounding readings, clipped to the active history.
    pub start: i64,
    pub end: i64,
    pub metrics: Vec<usize>,
    pub recoverable: bool,
}

#[derive(Default)]
pub struct Report {
    pub first: Option<i64>,
    pub last: Option<i64>,
    pub recovered: Option<i64>,
    pub gaps: Vec<Gap>,
    pub sd_gaps: Vec<Gap>,
    pub silent: Vec<usize>,
    pub windows: Vec<Window>,
}

struct Check {
    range: Range<i64>,
    step: i64,
    checked: Option<i64>,
}

pub fn defer(db: &mut Connection, mac: &str, w: Window, at: i64) -> Result<()> {
    let tx = db.transaction()?;
    tx.execute("DELETE FROM history_failures WHERE retry_after<=?", [at])?;
    tx.execute(
        "INSERT OR REPLACE INTO history_failures(station,start,until,step,retry_after)
         VALUES(?,?,?,?,?)",
        params![mac, w.start, w.end, w.step, at + RETRY],
    )?;
    tx.commit()?;
    Ok(())
}

fn checks(db: &Connection, mac: &str, since: i64, at: i64) -> Result<Vec<Check>> {
    // Older builds recorded a contiguous prefix of each UTC day. A partial
    // request in the new planner must never imply that the prefix was checked.
    let mut stmt = db.prepare(
        "SELECT start,until,step,checked FROM history_requests WHERE station=?1 AND until>=?2
         UNION ALL SELECT day,through,step,checked FROM fetched WHERE station=?1 AND through>=?2
         UNION ALL SELECT start,until,step,NULL FROM history_failures
           WHERE station=?1 AND until>=?2 AND retry_after>?3 AND retry_after<=?4
         ORDER BY 1",
    )?;
    // Ignore deferrals recorded in the future after a PC clock correction.
    let rows = stmt.query_map(params![mac, since, at, at + RETRY], |r| {
        Ok(Check {
            range: r.get(0)?..r.get::<_, i64>(1)?.saturating_add(1),
            step: r.get(2)?,
            checked: r.get(3)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

// Half-open ranges everywhere except at the API boundary.
fn merge(mut ranges: Vec<Range<i64>>) -> Vec<Range<i64>> {
    ranges.sort_unstable_by_key(|r| r.start);
    let mut merged: Vec<Range<i64>> = vec![];
    for range in ranges {
        if range.is_empty() {
            continue;
        }
        if let Some(last) = merged.last_mut()
            && range.start <= last.end
        {
            last.end = last.end.max(range.end);
        } else {
            merged.push(range);
        }
    }
    merged
}

fn subtract(needed: &[Range<i64>], attempts: &[Range<i64>]) -> Vec<Range<i64>> {
    let mut result = vec![];
    let mut i = 0;
    for span in needed {
        let mut start = span.start;
        while i < attempts.len() && attempts[i].end <= start {
            i += 1;
        }
        for r in &attempts[i..] {
            if r.start >= span.end {
                break;
            }
            if start < r.start {
                result.push(start..r.start);
            }
            start = start.max(r.end);
            if start >= span.end {
                break;
            }
        }
        if start < span.end {
            result.push(start..span.end);
        }
    }
    result
}

fn round_up(t: i64, step: i64) -> i64 {
    (t + step - 1).div_euclid(step) * step
}

// Work only from holes that are still due. Padding a request must never
// cross an age boundary or re-fetch an intervening checked range.
fn batches(
    due: Vec<Range<i64>>,
    blocked: &[Range<i64>],
    tier: Range<i64>,
    step: i64,
) -> Vec<Range<i64>> {
    let mut result: Vec<Range<i64>> = vec![];
    for span in due {
        let i = blocked.partition_point(|r| r.end <= span.start);
        let left = blocked[..i]
            .last()
            .map_or(tier.start, |r| tier.start.max(r.end));
        let right = blocked.get(i).map_or(tier.end, |r| tier.end.min(r.start));
        let start = (span.start.div_euclid(step) * step).max(left);
        let end = round_up(span.end, step).min(right);
        if let Some(last) = result.last_mut()
            && last.end >= left
            && start - last.end <= BATCH_GAP
        {
            last.end = end;
        } else {
            result.push(start..end);
        }
    }
    result
}

fn gaps(db: &Connection, since: i64, at: i64, report: &mut Report) -> Result<Option<i64>> {
    struct Channel {
        metric: usize,
        first: i64,
        last: i64,
        local: bool,
    }
    let mut bounds = db.prepare(
        "SELECT key,(SELECT min(ts) FROM samples WHERE key=d.key),
                    (SELECT max(ts) FROM samples WHERE key=d.key),
                    EXISTS(SELECT 1 FROM samples WHERE key=d.key AND ts>=? AND source<>?)
         FROM metric_definitions d",
    )?;
    let mut timestamps = db.prepare(
        "SELECT ts FROM samples WHERE key=? AND ts>=? AND ts<=?
         AND (source<>? OR step<=?) ORDER BY ts",
    )?;
    let mut rows = bounds.query(params![at - HORIZON * DAY, CLOUD])?;
    let mut observed = vec![];
    while let Some(row) = rows.next()? {
        let Some(first) = row.get::<_, Option<i64>>(1)? else {
            continue;
        };
        let last: i64 = row.get(2)?;
        report.first = Some(report.first.map_or(first, |v| v.min(first)));
        report.last = Some(report.last.map_or(last, |v| v.max(last)));
        let key: String = row.get(0)?;
        // A derived value may be supplied by only one adapter. Check the
        // underlying measurements for continuity.
        if matches!(
            key.as_str(),
            "dewpoint"
                | "indewpoint"
                | "vpd"
                | "feelslike"
                | "apptemp"
                | "windchill"
                | "infeelslike"
                | "inapptemp"
        ) {
            continue;
        }
        let Some(metric) = METRICS
            .iter()
            .position(|m| m.key == key && !m.cloud.starts_with("battery."))
        else {
            continue;
        };
        observed.push(Channel {
            metric,
            first,
            last,
            local: row.get(3)?,
        });
    }
    // Ecowitt may return extra channels during a repair. Keep their history
    // without treating them as required in LAN packets or on the SD card.
    // An archive populated entirely by Ecowitt can still recover on its own.
    if observed.iter().any(|m| m.local) {
        observed.retain(|m| m.local);
    }
    let newest = observed.iter().map(|m| m.last).max().unwrap_or(at).min(at);
    let mut discover = None;
    for Channel {
        metric,
        first,
        last,
        ..
    } in observed
    {
        if last < at - HORIZON * DAY {
            continue;
        }
        let mut until = at - LAG;
        if last < newest - DAY {
            // A silent channel must not mask every subsequent outage. Keep
            // checking gaps within its recorded lifetime and flag it separately.
            report.silent.push(metric);
            until = until.min(last);
        } else {
            discover = Some(discover.map_or(first, |v: i64| v.max(first)));
        }
        if first >= until || since >= until {
            continue;
        }
        let mut prev = first.max(since);
        let mut record = |next: i64| {
            if next - prev > MAX_GAP {
                // A long run of e.g. ten-minute observations is one sparse
                // stretch. Coalesce while streaming, before combining sensors.
                if let Some(last) = report.gaps.last_mut()
                    && last.metrics[0] == metric
                    && last.end == prev
                {
                    last.end = next;
                } else {
                    report.gaps.push(Gap {
                        start: prev,
                        end: next,
                        metrics: vec![metric],
                        recoverable: false,
                    });
                }
            }
            prev = next;
        };
        let mut values =
            timestamps.query(params![METRICS[metric].key, since, until, CLOUD, MAX_GAP])?;
        while let Some(row) = values.next()? {
            record(row.get(0)?);
        }
        record(until);
    }

    // Display each outage once even when many measurements stopped together.
    report.gaps.sort_unstable_by_key(|g| g.start);
    let mut merged: Vec<Gap> = vec![];
    for gap in report.gaps.drain(..) {
        if let Some(last) = merged.last_mut()
            && gap.start <= last.end
        {
            last.end = last.end.max(gap.end);
            if !last.metrics.contains(&gap.metrics[0]) {
                last.metrics.push(gap.metrics[0]);
            }
        } else {
            merged.push(gap);
        }
    }
    report.gaps = merged;
    Ok(discover)
}

pub fn assess(db: &Connection, mac: &str, at: i64, days: i64, force: bool) -> Result<Report> {
    scan(db, mac, at, days, force, at - HORIZON * DAY)
}

pub fn plan(db: &Connection, mac: &str, at: i64, days: i64, force: bool) -> Result<Vec<Window>> {
    // Routine sync only needs the selected history and enough context to
    // catch a gap straddling its left edge. Health always checks two years.
    let since = (at - days.clamp(1, HORIZON) * DAY - MAX_GAP - 1).max(at - HORIZON * DAY);
    Ok(scan(db, mac, at, days, force, since)?.windows)
}

fn scan(db: &Connection, mac: &str, at: i64, days: i64, force: bool, since: i64) -> Result<Report> {
    let mut report = Report::default();
    let tx = db.unchecked_transaction()?;
    let discover = gaps(&tx, since, at, &mut report)?;
    let start = at - days.clamp(1, HORIZON) * DAY;
    let end = at - LAG + 1;
    let checks = checks(&tx, mac, start, at)?;
    report.recovered = tx.query_row(
        "SELECT max(recovered) FROM history_requests WHERE station=?",
        [mac],
        |r| r.get(0),
    )?;
    tx.commit()?;
    let mut needed: Vec<_> = report
        .gaps
        .iter()
        .map(|g| g.start + 1..if g.end == end - 1 { end } else { g.end })
        .collect();
    // Discover earlier history separately. The first reading is already
    // present and should not become an isolated request between checked spans.
    needed.push(start..discover.unwrap_or(end).min(end));
    let needed = merge(needed);
    let mut recoverable = Vec::new();
    let mut older = end;
    for (age, step, limit) in [
        (90, 300, DAY),
        (365, 1800, 7 * DAY),
        (HORIZON, 14400, 28 * DAY),
    ] {
        let from = start.max(at - age * DAY);
        if from >= older {
            break;
        }
        let spans = needed
            .iter()
            .map(|s| s.start.max(from)..s.end.min(older))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        let mut settled = vec![];
        let mut recent = vec![];
        for c in &checks {
            if force || c.step > step || c.range.start >= older || c.range.end <= from {
                continue;
            }
            let Some(checked) = c.checked else {
                // A failed response can only postpone a retry. It never
                // counts towards the successful checks that settle a range.
                recent.push(c.range.clone());
                continue;
            };
            if checked > at {
                continue;
            }
            // The older prefix of a successful check can settle on its own.
            settled.push(c.range.start..c.range.end.min(checked - 2 * DAY + 1));
            // Batch hourly fragments into six-hour retry groups. After one
            // delayed check, wait for the final check at two days of age.
            let retry_at = if checked >= c.range.end.saturating_add(RETRY - 1) {
                (c.range.end - 1).div_euclid(RETRY) * RETRY + RETRY + 2 * DAY
            } else {
                (checked.div_euclid(RETRY) + 2) * RETRY
            };
            if at < retry_at {
                recent.push(c.range.clone());
            }
        }
        let settled = merge(settled);
        let pending = subtract(&spans, &settled);
        recent.extend(settled);
        let blocked = merge(recent);
        let due = subtract(&spans, &blocked);
        recoverable.extend(pending);
        for interval in batches(due, &blocked, from..older, step).into_iter().rev() {
            let mut stop = interval.end;
            while stop > interval.start {
                let begin = if stop - interval.start > limit {
                    round_up(stop - limit, step)
                } else {
                    interval.start
                };
                report.windows.push(Window {
                    start: begin,
                    end: stop - 1,
                    step,
                });
                stop = begin;
            }
        }
        older = from;
    }
    // One long outage can include both an exhausted portion and a recent
    // portion still eligible for Ecowitt. Count it once, but expose the
    // exhausted part in the SD filter even while the outage is ongoing.
    let recoverable = merge(recoverable);
    for gap in &mut report.gaps {
        let i = recoverable.partition_point(|p| p.end <= gap.start + 1);
        gap.recoverable = recoverable.get(i).is_some_and(|p| p.start < gap.end);
        let range = gap.start..gap.end;
        for part in subtract(std::slice::from_ref(&range), &recoverable[i..]) {
            if part.end - part.start > MAX_GAP {
                report.sd_gaps.push(Gap {
                    start: part.start,
                    end: part.end,
                    metrics: gap.metrics.clone(),
                    recoverable: false,
                });
            }
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cloud, db,
        weather::{LAN, SD, Sample, now},
    };
    const STATION: &str = "test";

    fn archive() -> Result<Connection> {
        let mut db = Connection::open_in_memory()?;
        db::migrate(&mut db)?;
        Ok(db)
    }

    fn sample(key: &'static str, ts: i64, source: i64, step: i64) -> Sample {
        Sample {
            key,
            ts,
            value: 1.,
            source,
            step,
        }
    }

    #[test]
    fn only_missing_measurements_need_requests_and_sd_can_finish_them() -> Result<()> {
        let mut db = archive()?;
        let at = round_up(now(), 300);
        let start = at - DAY;
        let mut data = vec![];
        for i in 0..=288 {
            let time = start + i * 300;
            data.push(sample("tempinf", time, LAN, 0));
            if ![50, 51, 200].contains(&i) {
                data.push(sample("tempf", time, LAN, 0));
            }
        }
        db::insert(&mut db, &data)?;
        let report = assess(&db, STATION, at, 1, false)?;
        assert_eq!(report.first, Some(start));
        assert_eq!(report.last, Some(at));
        assert_eq!(report.gaps.len(), 2);
        assert!(
            report
                .gaps
                .iter()
                .all(|g| g.metrics.len() == 1 && METRICS[g.metrics[0]].key == "tempf")
        );
        assert_eq!(report.windows.len(), 2);
        let win = report.windows[0];
        assert_eq!(
            (win.start, win.end),
            (start + 199 * 300, start + 201 * 300 - 1)
        );
        cloud::store(
            &mut db,
            STATION,
            win,
            &[sample("tempf", start + 200 * 300, CLOUD, 300)],
        )?;
        let report = assess(&db, STATION, at + 1, 1, false)?;
        assert_eq!(report.gaps.len(), 1);
        assert!(report.recovered.is_some());
        assert_eq!(report.windows.len(), 1);
        let sd = [
            sample("tempf", start + 50 * 300, SD, 60),
            sample("tempf", start + 51 * 300, SD, 60),
        ];
        assert_eq!(db::insert(&mut db, &sd)?, 2);
        assert_eq!(db::insert(&mut db, &sd)?, 0);
        let done = assess(&db, STATION, at + 1, 1, true)?;
        assert!(done.gaps.is_empty() && done.windows.is_empty());
        Ok(())
    }

    #[test]
    fn silent_and_locally_derived_channels_do_not_mask_an_outage() -> Result<()> {
        let mut db = archive()?;
        let at = round_up(now(), 300);
        let start = at - 5 * DAY;
        let mut data = vec![sample("uv", start, LAN, 0)];
        for i in 0..=5 * 288 {
            let time = start + i * 300;
            if !(602..625).contains(&i) {
                for key in ["tempf", "humidity", "tempinf", "humidityin"] {
                    data.push(sample(key, time, SD, 300));
                }
            }
            if i == 0 || i == 5 * 288 {
                for key in [
                    "dewpoint",
                    "indewpoint",
                    "vpd",
                    "wh65batt",
                    "feelslike",
                    "apptemp",
                    "infeelslike",
                    "inapptemp",
                    "windchill",
                ] {
                    data.push(sample(key, time, LAN, 0));
                }
            }
        }
        db::insert(&mut db, &data)?;
        let report = assess(&db, STATION, at, 5, false)?;
        assert_eq!(report.silent.len(), 1);
        assert_eq!(METRICS[report.silent[0]].key, "uv");
        assert_eq!(report.gaps.len(), 1);
        assert_eq!(report.gaps[0].end - report.gaps[0].start, 2 * 3600);
        assert_eq!(report.gaps[0].metrics.len(), 4);
        assert_eq!(report.windows.len(), 1);
        assert_eq!(
            report.windows[0].end - report.windows[0].start,
            2 * 3600 - 1
        );
        Ok(())
    }

    #[test]
    fn an_early_sd_channel_does_not_hide_another_channels_history() -> Result<()> {
        let mut db = archive()?;
        let at = round_up(now(), 300);
        let mut data = vec![];
        for i in 0..=2 * 288 {
            let t = at - i * 300;
            data.push(sample("tempf", t, SD, 300));
            if i <= 12 {
                data.push(sample("tempinf", t, LAN, 0));
            }
        }
        db::insert(&mut db, &data)?;
        let report = assess(&db, STATION, at, 2, false)?;
        assert!(report.gaps.is_empty());
        assert_eq!(report.windows[0].end, at - 3600 - 1);
        assert_eq!(report.windows.last().unwrap().start, at - 2 * DAY);
        Ok(())
    }

    #[test]
    fn recovery_does_not_make_cloud_extras_into_required_sensors() -> Result<()> {
        let mut db = archive()?;
        let at = now();
        let mut data = vec![];
        for i in 0..=30 * 288 {
            let t = at - i * 300;
            if (150..174).contains(&i) {
                for key in ["tempf", "humidity", "feelslike", "apptemp"] {
                    data.push(sample(key, t, CLOUD, 300));
                }
            } else {
                data.push(sample("tempf", t, LAN, 0));
            }
        }
        db::insert(&mut db, &data)?;
        let report = assess(&db, STATION, at, 30, true)?;
        assert!(report.gaps.is_empty() && report.windows.is_empty() && report.silent.is_empty());
        // Until a local source is present, cloud measurements still count.
        db.execute("DELETE FROM samples WHERE source=?", [LAN])?;
        let cloud_only = assess(&db, STATION, at, 30, false)?;
        assert_eq!(cloud_only.gaps.len(), 1);
        assert_eq!(cloud_only.gaps[0].metrics.len(), 2);
        assert!(!cloud_only.windows.is_empty());
        Ok(())
    }

    #[test]
    fn nearby_dropouts_share_requests_without_crossing_a_cooldown() -> Result<()> {
        let start = 1_800_000_000;
        for every in [9, 12, 15, 30] {
            let mut db = archive()?;
            let data = (0..1440)
                .filter(|i| i % every == 0 || i % every >= 6)
                .map(|i| sample("tempf", start + 60 * i, LAN, 0))
                .collect::<Vec<_>>();
            db::insert(&mut db, &data)?;
            let at = start + DAY;
            assert_eq!(plan(&db, STATION, at, 1, false)?.len(), 1);
            let blocked = Window {
                start: start + 12 * 3600,
                end: start + 12 * 3600 + 599,
                step: 300,
            };
            defer(&mut db, STATION, blocked, at)?;
            let retry = plan(&db, STATION, at, 1, false)?;
            assert_eq!(retry.len(), 2);
            assert!(retry[0].start > blocked.end && retry[1].end < blocked.start);
        }
        Ok(())
    }

    #[test]
    fn correcting_a_fast_clock_cannot_extend_a_failed_request_cooldown() -> Result<()> {
        let mut db = archive()?;
        let at = 1_800_000_000;
        let w = plan(&db, STATION, at, 1, false)?[0];
        defer(&mut db, STATION, w, at + DAY)?;
        assert_eq!(plan(&db, STATION, at, 1, false)?.len(), 1);
        defer(&mut db, STATION, w, at)?;
        assert!(plan(&db, STATION, at, 1, false)?.is_empty());
        Ok(())
    }

    #[test]
    fn two_bad_ranges_cool_down_independently_and_never_settle() -> Result<()> {
        let mut db = archive()?;
        let at = 1_800_000_000;
        let original = plan(&db, STATION, at, 7, false)?;
        for w in &original[..2] {
            defer(&mut db, STATION, *w, at)?;
        }
        let next = assess(&db, STATION, at, 7, false)?;
        assert_eq!(next.windows.len(), original.len() - 2);
        assert_eq!(next.windows[0].end, original[2].end);
        assert!(next.recovered.is_none());
        assert_eq!(plan(&db, STATION, at, 7, true)?.len(), original.len());
        assert_eq!(plan(&db, "other", at, 7, false)?.len(), original.len());
        let retry = plan(&db, STATION, at + RETRY, 7, false)?;
        for w in &original[..2] {
            assert!(retry.iter().any(|r| r.start <= w.start && w.start <= r.end));
        }
        Ok(())
    }

    #[test]
    fn frequent_short_dropouts_and_hourly_retries_are_batched() -> Result<()> {
        let mut db = archive()?;
        let start = 1800000000;
        let mut data = vec![];
        for i in 0..=200 {
            data.push(sample("tempf", start + i * 420, LAN, 0));
            data.push(sample("tempf", start + i * 420 + 60, LAN, 0));
        }
        db::insert(&mut db, &data)?;
        assert_eq!(plan(&db, STATION, start + DAY, 1, false)?.len(), 1);
        // Keep a continuous outage open. Each hour a successful empty
        // response must not trigger another wave of individual retries.
        let mut count = 0;
        for i in 0..96 {
            let at = start + DAY + i * 3600;
            let windows = plan(&db, STATION, at, 4, false)?;
            if i >= 72 {
                count += windows.len();
            }
            for w in windows {
                db.execute(
                    "INSERT OR REPLACE INTO history_requests VALUES (?1,?2,?3,?4,?5,NULL)",
                    params![STATION, w.start, w.end, w.step, at],
                )?;
            }
        }
        assert!(count <= 40, "{count} requests in one day");
        Ok(())
    }

    #[test]
    fn real_clock_gaps_cross_midnight_and_do_not_double_count_sensors() -> Result<()> {
        let mut db = archive()?;
        let midnight = now() / DAY * DAY;
        let at = midnight + LAG + 331;
        for key in ["tempf", "humidity"] {
            db::insert(
                &mut db,
                &[
                    sample(key, midnight - 500, LAN, 0),
                    sample(key, midnight - 170, SD, 300),
                    sample(key, midnight + 161, CLOUD, 300),
                ],
            )?;
        }
        let report = assess(&db, STATION, at, 1, false)?;
        assert_eq!(report.gaps.len(), 1);
        let g = &report.gaps[0];
        assert_eq!(
            (g.start, g.end, g.metrics.len()),
            (midnight - 170, midnight + 161, 2)
        );
        Ok(())
    }

    #[test]
    fn sync_keeps_gaps_crossing_the_lookback_and_skips_checked_parts() -> Result<()> {
        let mut db = archive()?;
        let at = round_up(now(), 300);
        let start = at - 5 * DAY;
        db::insert(
            &mut db,
            &[
                sample("tempf", start - 300, LAN, 0),
                sample("tempf", start + 60, LAN, 0),
                sample("tempf", start + 360, SD, 60),
                sample("tempf", start + 2760, SD, 60),
            ],
        )?;
        let rest = (1..=12)
            .map(|i| sample("tempf", start + 2760 + 300 * i, SD, 300))
            .collect::<Vec<_>>();
        db::insert(&mut db, &rest)?;
        // The middle of the second outage has already returned an empty response.
        let w = Window {
            start: start + 1000,
            end: start + 1799,
            step: 300,
        };
        cloud::store(&mut db, STATION, w, &[])?;
        let windows = plan(&db, STATION, at + 1, 5, false)?;
        let last = &windows[windows.len() - 2..];
        assert_eq!(
            last.iter()
                .map(|w| (w.start - start, w.end - start))
                .collect::<Vec<_>>(),
            [(1800, 2999), (1, 999)]
        );
        Ok(())
    }

    #[test]
    fn empty_success_cools_down_then_retries_and_leaves_an_sd_gap() -> Result<()> {
        let mut db = archive()?;
        let at = now() + 1;
        db::insert(&mut db, &[sample("tempf", at - DAY, LAN, 0)])?;
        let w = cloud::plan(&db, STATION, at, 1, false)?[0];
        cloud::store(&mut db, STATION, w, &[])?;
        let cooling = assess(&db, STATION, at, 1, false)?;
        assert!(cooling.windows.is_empty() && cooling.gaps[0].recoverable);
        assert!(cooling.recovered.is_none());
        assert!(assess(&db, STATION, at + RETRY + 60, 1, false)?.windows[0].start <= at);
        db.execute("UPDATE history_requests SET checked=until+?", [2 * DAY])?;
        let settled = assess(&db, STATION, at + 3 * DAY, 5, false)?;
        assert!(settled.gaps[0].recoverable);
        assert_eq!(settled.sd_gaps.len(), 1);
        assert_eq!(settled.sd_gaps[0].start, at - DAY);
        assert!(
            settled
                .windows
                .iter()
                .all(|w| w.end < at - DAY || w.start > at - LAG)
        );
        assert!(
            assess(&db, STATION, at + 3 * DAY, 5, true)?
                .windows
                .iter()
                .any(|w| w.start <= at - 3600 && w.end >= at - 3600)
        );
        Ok(())
    }

    #[test]
    fn coarse_history_does_not_close_a_hole_or_loop_and_old_gaps_expire() -> Result<()> {
        let mut db = archive()?;
        let at = now() + 1;
        let past = at - 100 * DAY;
        db::insert(
            &mut db,
            &[
                sample("tempf", past, SD, 60),
                sample("tempf", past + 600, SD, 60),
            ],
        )?;
        let plan = cloud::plan(&db, STATION, at, 730, false)?;
        assert!(plan.iter().all(|w| w.start >= at - HORIZON * DAY));
        let win = plan
            .into_iter()
            .find(|w| w.start <= past + 300 && w.end >= past + 300)
            .unwrap();
        assert_eq!(win.step, 1800);
        cloud::store(
            &mut db,
            STATION,
            win,
            &[sample("tempf", past + 300, CLOUD, 1800)],
        )?;
        let report = assess(&db, STATION, at, 730, false)?;
        assert!(report.gaps.iter().any(|g| g.start == past));
        assert!(
            report
                .windows
                .iter()
                .all(|w| w.end < win.start || w.start > win.end)
        );
        let later = assess(&db, STATION, at + HORIZON * DAY, 730, false)?;
        assert!(later.gaps.iter().all(|g| g.start >= at));
        assert_eq!(later.first, Some(past));
        Ok(())
    }
}
