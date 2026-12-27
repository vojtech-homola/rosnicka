//! Published layers from ČHMÚ's radar and MTG viewers. Only measured radar
//! frames are selected, never lightning or extrapolated precipitation.
use crate::{
    forecast::Location,
    online::{self, Feed},
};
use anyhow::{Context, Result, ensure};
use chrono::NaiveDateTime;
use eframe::egui::{self, TextureHandle, TextureOptions};
use reqwest::blocking::Client;
use serde::Deserialize;
use std::{io::Cursor, time::Instant};

const RADAR_PATH: &str = "input_data/czrad-z_max3d_masked/pacz2gmaps3.z_max3d.";
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Product {
    Radar,
    Satellite,
}

#[derive(Clone)]
pub struct Sequence {
    pub terrain: Option<TextureHandle>,
    pub borders: TextureHandle,
    pub legend: Option<TextureHandle>,
    pub frames: Vec<(i64, TextureHandle)>,
}

#[derive(Default)]
pub struct Viewer {
    pub feed: Feed<Sequence>,
    pub frame: usize,
    pub playing: Option<Instant>,
}

fn timestamp(text: &str) -> Option<i64> {
    NaiveDateTime::parse_from_str(text, "%Y%m%d%H%M")
        .ok()
        .map(|ts| ts.and_utc().timestamp())
}

fn radar_list(bytes: &[u8]) -> Result<Vec<(i64, String)>> {
    let list = std::str::from_utf8(bytes)?;
    Ok(list
        .split(RADAR_PATH)
        .skip(1)
        .filter_map(|s| {
            let (stamp, _) = s.split_once(".0.png")?;
            if stamp.len() != 13 || stamp.as_bytes()[8] != b'.' {
                return None;
            }
            let ts = timestamp(&stamp.replace('.', ""))?;
            Some((ts, format!("{RADAR_PATH}{stamp}.0.png")))
        })
        .collect())
}

fn satellite_list(bytes: &[u8]) -> Result<Vec<(i64, String)>> {
    #[derive(Deserialize)]
    struct Listing {
        data: Vec<Entry>,
    }
    #[derive(Deserialize)]
    struct Entry {
        url: String,
        timestamp: String,
    }
    let list: Listing = serde_json::from_slice(bytes)?;
    Ok(list
        .data
        .into_iter()
        .filter_map(|entry| {
            let path = entry.url;
            if !path.starts_with("input_data/")
                || !path.ends_with(".jpeg")
                || path.contains("..")
                || !path
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"/_-.".contains(&b))
            {
                return None;
            }
            Some((timestamp(&entry.timestamp)?, path))
        })
        .collect())
}

pub fn decode_texture(
    ctx: &egui::Context,
    path: &str,
    bytes: Vec<u8>,
    options: TextureOptions,
) -> Result<TextureHandle> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(3000);
    limits.max_image_height = Some(2000);
    reader.limits(limits);
    let image = reader.decode()?.into_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    Ok(ctx.load_texture(
        path,
        egui::ColorImage::from_rgba_unmultiplied(size, &image),
        options,
    ))
}

impl Product {
    pub fn site(self) -> &'static str {
        match self {
            Self::Radar => "https://produkty.chmi.cz/radar/",
            Self::Satellite => "https://produkty.chmi.cz/druzice/",
        }
    }

    fn list(self, client: &Client) -> Result<Vec<(i64, String)>> {
        let endpoint = match self {
            Self::Radar => "listing.php?prod=maxz_mask-li&nselect=12&nselect_fct=0",
            Self::Satellite => {
                "getImages.php?satellite=mtg&projection=cz&product=ir_105&time_range=3"
            }
        };
        let bytes = online::bytes(client.get(format!("{}{endpoint}", self.site())))?;
        let mut frames = match self {
            Self::Radar => radar_list(&bytes)?,
            Self::Satellite => satellite_list(&bytes)?,
        };
        frames.sort_unstable_by_key(|f| f.0);
        frames.dedup_by_key(|f| f.0);
        let last = frames.last().context("No images")?.0;
        frames.retain(|f| f.0 >= last - 3600);
        frames.reverse();
        frames.truncate(13);
        Ok(frames)
    }

    pub fn fetch(self, ctx: egui::Context, previous: Option<Sequence>) -> Result<Sequence> {
        let client = online::client()?;
        let list = self.list(&client)?;
        let texture = |path: &str| -> Result<TextureHandle> {
            let bytes = online::bytes(client.get(format!("{}{path}", self.site())))?;
            let options = if path.starts_with(RADAR_PATH) {
                TextureOptions::NEAREST
            } else {
                TextureOptions::LINEAR
            };
            decode_texture(&ctx, path, bytes, options)
        };
        let mut sequence = match previous {
            Some(data) => data,
            None => match self {
                Self::Radar => Sequence {
                    terrain: Some(texture("und/pacz2gmaps9.oro_col2sharp40.jpg")?),
                    borders: texture("und/pacz2gmaps9.und3.png")?,
                    legend: Some(texture("scl/scl-dbz-mmh.png")?),
                    frames: vec![],
                },
                Self::Satellite => Sequence {
                    terrain: None,
                    borders: texture("und/msgcz-1160x800.und.010.hranice.png")?,
                    legend: None,
                    frames: vec![],
                },
            },
        };
        let old = std::mem::take(&mut sequence.frames);
        for (ts, path) in list {
            let frame = if let Some((_, image)) = old.iter().find(|f| f.0 == ts) {
                image.clone()
            } else {
                match texture(&path) {
                    Ok(image) => image,
                    Err(err) if sequence.frames.is_empty() => return Err(err),
                    Err(_) => break,
                }
            };
            sequence.frames.push((ts, frame));
        }
        ensure!(!sequence.frames.is_empty(), "No frames");
        sequence.frames.reverse();
        Ok(sequence)
    }

    // Radar images include vertical cross sections above and to the right of
    // the 598 × 378 map. Apply the same crop to all registered layers.
    pub fn map_bounds(self) -> (egui::Rect, f32) {
        match self {
            Self::Radar => (
                egui::Rect::from_min_max(egui::pos2(0., 82. / 460.), egui::pos2(598. / 680., 1.)),
                598. / 378.,
            ),
            Self::Satellite => (
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                1160. / 800.,
            ),
        }
    }

    // Projection and native image bounds from the two ČHMÚ viewers.
    pub fn marker(self, location: &Location) -> Option<(f32, f32)> {
        let (lat, lon) = location.coords();
        let lat = lat.to_radians();
        let (x, y) = match self {
            Self::Radar => {
                let x = 6378.137 * lon.to_radians();
                let y = 6378.137 * lat.tan().asinh();
                (
                    (x - 1254.611075) / (1.5557 * 598.),
                    (6702.388925 - y) / (1.5557 * 378.),
                )
            }
            Self::Satellite => {
                // Gnomonic projection, one kilometre per pixel.
                let origin = 50.008_f64.to_radians();
                let delta = (lon - 14.447).to_radians();
                let cos_c = origin.sin() * lat.sin() + origin.cos() * lat.cos() * delta.cos();
                if cos_c <= 0. {
                    return None;
                }
                let scale = 6378.144 / cos_c;
                let x = scale * lat.cos() * delta.sin();
                let y = scale * (origin.cos() * lat.sin() - origin.sin() * lat.cos() * delta.cos());
                ((531. + x) / 1160., (404. - y) / 800.)
            }
        };
        ((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y)).then_some((x as f32, y as f32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_observed_frames_from_the_expected_host() -> Result<()> {
        let data = format!(
            r#"<option value="./{RADAR_PATH}20260101.1230.0.png;./other.png">
            <option value="./input_data/czrad-z_max3d_fct_masked/forecast.png">"#
        );
        let radar = radar_list(data.as_bytes())?;
        let sat = satellite_list(
            br#"{"data":[{"timestamp":"202601011230","url":"input_data/test.jpeg"},
            {"timestamp":"202601011240","url":"https://example.org/a.jpeg"},
            {"timestamp":"202601011240","url":"input_data/../a.jpeg"}]}"#,
        )?;
        assert_eq!(radar.len(), 1);
        assert_eq!(sat.len(), 1);
        assert_eq!(radar[0].0, sat[0].0);
        Ok(())
    }

    #[test]
    fn markers_use_the_product_projection() {
        let origin = Location::new(String::new(), 50.008, 14.447).unwrap();
        let outside = Location::new(String::new(), 0., 0.).unwrap();
        let (x, y) = Product::Satellite.marker(&origin).unwrap();
        assert!((x * 1160. - 531.).abs() < 0.01 && (y * 800. - 404.).abs() < 0.01);
        let (x, y) = Product::Radar.marker(&origin).unwrap();
        assert!((x * 598. - 227.).abs() < 2. && (y * 378. - 163.).abs() < 2.);
        assert!(Product::Radar.marker(&outside).is_none());
        assert!(Product::Satellite.marker(&outside).is_none());
    }
}
