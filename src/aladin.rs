//! ČHMÚ's ALADIN viewer publishes the model runs and a grid of links to PNGs.
//! The filenames are opaque. Read them from the grid for the selected run.
use crate::{
    maps::decode_texture,
    online::{self, Feed},
    weather::Lang,
};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, NaiveDateTime};
use eframe::egui::{self, TextureHandle, TextureOptions};
use std::{
    collections::{BTreeMap, VecDeque},
    time::Instant,
};

pub const SITE: &str = "https://produkty.chmi.cz/aladin/";
pub const BASE: &str = "images/radarLight.jpg";

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Layer(pub &'static str, &'static str, &'static str);

impl Layer {
    pub fn label(self, t: Lang) -> &'static str {
        t.t(self.1, self.2)
    }
    pub fn precipitation(self) -> bool {
        matches!(self.0, "R3" | "R24")
    }
}

pub const LAYERS: [Layer; 11] = [
    Layer("T", "Teplota ve 2 m (°C)", "Temperature at 2 m (°C)"),
    Layer("R3", "Srážky za 3 h (mm)", "3-hour precipitation (mm)"),
    Layer("R24", "Srážky za 24 h (mm)", "24-hour precipitation (mm)"),
    Layer("W", "Vítr v 10 m a tlak", "Wind at 10 m and pressure"),
    Layer("C", "Celková oblačnost", "Total cloud cover"),
    Layer("Cl", "Nízká oblačnost", "Low clouds"),
    Layer("Cm", "Střední oblačnost", "Mid-level clouds"),
    Layer("Ch", "Vysoká oblačnost", "High clouds"),
    Layer("H", "Relativní vlhkost ve 2 m (%)", "Humidity at 2 m (%)"),
    Layer(
        "Txn",
        "Min. a max. teplota (°C)",
        "Min/max temperature (°C)",
    ),
    Layer("V", "Ventilační index (m²/s)", "Ventilation index (m²/s)"),
];

pub struct Frame {
    pub valid: i64,
    pub path: String,
}

pub struct Catalog {
    pub runs: Vec<i64>,
    pub issued: i64,
    pub frames: BTreeMap<&'static str, Vec<Frame>>,
}

fn runs(html: &str) -> Result<Vec<i64>> {
    let (_, select) = html
        .split_once("id=\"dateToLoadSelector\"")
        .context("Missing model runs")?;
    let (select, _) = select
        .split_once("</select>")
        .context("Incomplete model runs")?;
    let mut runs: Vec<_> = select
        .split("value=\"")
        .skip(1)
        .filter_map(|s| {
            let (value, _) = s.split_once('"')?;
            if value.len() != 10 || !value.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            Some(
                NaiveDateTime::parse_from_str(&format!("{value}00"), "%Y%m%d%H%M")
                    .ok()?
                    .and_utc()
                    .timestamp(),
            )
        })
        .collect();
    runs.sort_unstable_by(|a, b| b.cmp(a));
    runs.dedup();
    ensure!(!runs.is_empty(), "No ALADIN runs");
    Ok(runs)
}

fn run_id(issued: i64) -> Result<String> {
    Ok(DateTime::from_timestamp(issued, 0)
        .context("Invalid model run")?
        .format("%Y%m%d%H")
        .to_string())
}

impl Catalog {
    pub fn fetch(selected: Option<i64>) -> Result<Self> {
        let client = online::client()?;
        let html = online::bytes(client.get(SITE))?;
        let runs = runs(std::str::from_utf8(&html)?)?;
        let issued = selected.filter(|ts| runs.contains(ts)).unwrap_or(runs[0]);
        let params = LAYERS.map(|l| l.0).join(",");
        let grid = online::bytes(client.post(format!("{SITE}getMaps.php")).form(&[
            ("date", run_id(issued)?.as_str()),
            ("params", params.as_str()),
            ("mode", "vertical"),
        ]))?;
        let frames = Self::parse(issued, std::str::from_utf8(&grid)?)?;
        Ok(Self {
            runs,
            issued,
            frames,
        })
    }

    fn parse(issued: i64, html: &str) -> Result<BTreeMap<&'static str, Vec<Frame>>> {
        let prefix = format!("adjusted_data/{}/", run_id(issued)?);
        // One header followed by +0h through +72h. Count empty cells too.
        // Reject a changed grid layout rather than assigning the wrong times.
        let rows: Vec<_> = html.split("class=\"time-row\"").skip(2).collect();
        ensure!(rows.len() == 25, "Unexpected ALADIN time grid");
        let mut frames = BTreeMap::<_, Vec<_>>::new();
        for (i, row) in rows.iter().enumerate() {
            for cell in row.split("data-param=\"").skip(1) {
                let Some((code, cell)) = cell.split_once('"') else {
                    continue;
                };
                let Some(layer) = LAYERS.iter().find(|l| l.0 == code) else {
                    continue;
                };
                let Some((_, link)) = cell.split_once("href=\"") else {
                    continue;
                };
                let Some((path, _)) = link.split_once('"') else {
                    continue;
                };
                let Some(file) = path
                    .strip_prefix(&prefix)
                    .and_then(|s| s.strip_suffix(".png"))
                else {
                    continue;
                };
                if file.is_empty() || !file.bytes().all(|b| b.is_ascii_hexdigit()) {
                    continue;
                }
                frames.entry(layer.0).or_default().push(Frame {
                    valid: issued + i as i64 * 3 * 3600,
                    path: path.into(),
                });
            }
        }
        ensure!(!frames.is_empty(), "Missing ALADIN images");
        Ok(frames)
    }
}

#[derive(Default)]
pub struct Viewer {
    pub catalog: Feed<Catalog>,
    pub layer: usize,
    pub valid: Option<i64>,
    pub playing: Option<Instant>,
    pub images: Images,
}

// Keep at most one full animation plus its background in GPU memory.
#[derive(Default)]
pub struct Images(VecDeque<(String, Feed<TextureHandle>)>);
impl Images {
    pub fn poll(&mut self, ctx: &egui::Context) {
        for (_, feed) in &mut self.0 {
            feed.poll(ctx);
        }
    }
    pub fn get(&self, path: &str) -> Option<&TextureHandle> {
        self.0.iter().find(|(key, _)| key == path)?.1.data.as_ref()
    }
    pub fn failed(&self, path: &str) -> bool {
        self.0.iter().any(|(key, feed)| key == path && feed.failed)
    }
    pub fn clear_failures(&mut self) {
        self.0.retain(|(_, feed)| !feed.failed);
    }
    pub fn request(&mut self, ctx: &egui::Context, path: &str) {
        if let Some(i) = self.0.iter().position(|(key, _)| key == path) {
            let item = self.0.remove(i).unwrap();
            self.0.push_front(item);
            return;
        }
        // Scrubbing through the timeline should not start a batch of downloads.
        if self.0.iter().any(|(_, feed)| feed.loading()) {
            return;
        }
        let key = path.to_owned();
        let context = ctx.clone();
        let mut feed = Feed::default();
        feed.load(move || {
            let bytes = online::bytes(online::client()?.get(format!("{SITE}{key}")))?;
            decode_texture(&context, &key, bytes, TextureOptions::LINEAR)
        });
        self.0.push_front((path.into(), feed));
        self.0.truncate(26);
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn published_run_and_sparse_layers_use_utc_grid_positions() -> Result<()> {
        let runs = runs(
            r#"<select id="dateToLoadSelector"><option value="2026032818"><option value="2026032900"><option value="invalid"></select>"#,
        )?;
        assert_eq!(runs.len(), 2);
        let run = runs[0];
        assert_eq!(run_id(run)?, "2026032900");
        let row = r#"<div class="time-row">"#;
        let mut html = row.to_owned();
        for i in 0..25 {
            html.push_str(row);
            html.push_str(
                r#"<div data-param="T"><a href="adjusted_data/2026032900/abc.png"></a></div>"#,
            );
            html.push_str(r#"<div data-param="R3">"#);
            if i == 1 || i == 24 {
                html.push_str(r#"<a href="adjusted_data/2026032900/def.png">"#);
            }
            html.push_str(
                r#"</div><div data-param="W"><a href="adjusted_data/2026032818/123.png"></a></div>
                <div data-param="Cl"><a href="adjusted_data/2026032900/../abc.png"></a></div>
                <div data-param="C"><a href="https://example.org/file.png"></a></div>"#,
            );
        }
        let frames = Catalog::parse(run, &html)?;
        assert_eq!(frames.len(), 2);
        assert_eq!(frames["T"].len(), 25);
        assert_eq!(frames["R3"].len(), 2);
        assert_eq!(frames["R3"][0].valid, run + 3 * 3600);
        assert_eq!(frames["R3"][1].valid, run + 72 * 3600);
        assert!(Catalog::parse(run, row).is_err());
        Ok(())
    }
}
