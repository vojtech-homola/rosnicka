use super::*;
use crate::maps::Product;
use std::time::{Duration, Instant};

impl App {
    pub(super) fn map_page(&mut self, ui: &mut Ui) {
        let t = self.edit.lang;
        let radar = self.page == Page::Radar;
        let (product, viewer, label, source, interval) = if radar {
            (
                Product::Radar,
                &mut self.radar,
                t.t("Srážkový radar", "Rain radar"),
                "ČHMÚ · CZRAD MAX Z",
                300,
            )
        } else {
            (
                Product::Satellite,
                &mut self.satellite,
                t.t("Satelit", "Satellite"),
                "ČHMÚ · EUMETSAT · Meteosat MTG IR 10.5 µm",
                600,
            )
        };
        ui.horizontal_wrapped(|ui| {
            ui.heading(label);
            ui.hyperlink_to(source, product.site());
            ui.hyperlink_to("CC BY 4.0", "https://creativecommons.org/licenses/by/4.0/");
        });
        if self.preview {
            panel(ui).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                title(
                    ui,
                    if radar { ic::CLOUD_RAIN } else { ic::GLOBE },
                    t.t("Ukázka bez připojení", "Offline preview"),
                );
                ui.label(t.t(
                    "Aktuální snímky ČHMÚ jsou dostupné v běžném režimu.",
                    "Live images from ČHMÚ are available in normal mode.",
                ));
            });
            return;
        }
        if viewer.feed.poll(ui.ctx()) {
            viewer.frame = viewer.feed.data.as_ref().unwrap().frames.len() - 1;
        }
        let refresh = ui
            .horizontal_wrapped(|ui| {
                let clicked = ui
                    .add_enabled(
                        viewer.feed.due(30) || (viewer.feed.failed && !viewer.feed.loading()),
                        Button::new(format!(
                            "{}  {}",
                            ic::ARROW_CLOCKWISE,
                            t.t("Obnovit", "Refresh")
                        )),
                    )
                    .clicked();
                if viewer.feed.loading() {
                    ui.spinner();
                }
                if viewer.feed.failed {
                    ui.colored_label(
                        ui.visuals().error_fg_color,
                        t.t(
                            "Nové snímky se nepodařilo načíst.",
                            "Could not load new images.",
                        ),
                    );
                }
                if let Some(data) = &viewer.feed.data {
                    let last = data.frames.len() - 1;
                    timeline(ui, t, &mut viewer.frame, last, &mut viewer.playing, true);
                    ui.strong(format_time(
                        data.frames[viewer.frame].0,
                        "%d. %m. %Y   %H:%M %Z",
                    ));
                    if now() - data.frames[last].0 > interval * 4 {
                        ui.colored_label(
                            ui.visuals().warn_fg_color,
                            t.t("Starší data", "Stale data"),
                        );
                    }
                }
                clicked
            })
            .inner;
        if refresh || viewer.feed.due(interval) {
            let previous = viewer.feed.data.clone();
            let ctx = ui.ctx().clone();
            viewer.feed.load(move || product.fetch(ctx, previous));
            ui.ctx().request_repaint();
        }
        let Some(data) = &viewer.feed.data else {
            return;
        };
        let (uv, aspect) = product.map_bounds();
        let height = (ui.ctx().content_rect().height() - 225.).max(310.);
        let width = (ui.available_width() - if radar { 86. } else { 0. }).min(aspect * height);
        let size = vec2(width, width / aspect);
        let marker = self
            .cfg
            .location
            .as_ref()
            .and_then(|loc| product.marker(loc));
        ui.horizontal(|ui| {
            ui.add_space(
                ((ui.available_width() - size.x - if radar { 86. } else { 0. }) * 0.5).max(0.),
            );
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            let layer = |image: &TextureHandle, color: C| {
                ui.painter().image(image.id(), rect, uv, color);
            };
            if let Some(terrain) = &data.terrain {
                layer(terrain, C::WHITE);
            }
            layer(
                &data.frames[viewer.frame].1,
                if radar {
                    C::from_white_alpha(215)
                } else {
                    C::WHITE
                },
            );
            layer(&data.borders, C::WHITE);
            if let Some((x, y)) = marker {
                let p = rect.min + vec2(x * size.x, y * size.y);
                ui.painter().circle(p, 7., C::WHITE, Stroke::new(1.5, INK));
                ui.painter().circle_filled(p, 4., C::from_rgb(206, 46, 87));
            }
            if let Some(legend) = &data.legend {
                let (key, _) = ui.allocate_exact_size(
                    legend.resolution_vec2() + Vec2::splat(10.),
                    Sense::hover(),
                );
                ui.painter().rect_filled(key, 6., WHITE);
                ui.painter().image(
                    legend.id(),
                    key.shrink(5.),
                    Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                    WHITE,
                );
            }
        });
        ui.horizontal_wrapped(|ui| {
            if marker.is_some()
                && let Some(loc) = &self.cfg.location
            {
                ui.strong(format!("{} {}", ic::MAP_PIN, loc.label()));
            }
            ui.colored_label(
                muted(ui),
                if radar {
                    t.t(
                        "Odrazivost v dBZ • intenzita srážek v mm/h je orientační.",
                        "Reflectivity in dBZ • precipitation intensity in mm/h is approximate.",
                    )
                } else {
                    t.t(
                        "Infračervený snímek • světlejší oblasti jsou chladnější.",
                        "Infrared image • lighter areas are colder.",
                    )
                },
            );
        });
    }
}

pub(super) fn timeline(
    ui: &mut Ui,
    t: Lang,
    frame: &mut usize,
    last: usize,
    playing: &mut Option<Instant>,
    ready: bool,
) {
    if ui
        .add_enabled(
            last > 0,
            Button::new(if playing.is_some() {
                format!("{}  {}", ic::PAUSE, t.t("Pozastavit", "Pause"))
            } else {
                format!("{}  {}", ic::PLAY, t.t("Přehrát", "Play"))
            }),
        )
        .clicked()
    {
        *playing = if playing.is_none() {
            Some(Instant::now())
        } else {
            None
        };
    }
    if let Some(start) = playing {
        if ready && start.elapsed() >= Duration::from_millis(650) {
            *frame = (*frame + 1) % (last + 1);
            *start = Instant::now();
        }
        ui.ctx().request_repaint_after(Duration::from_millis(80));
    }
    if ui
        .add_enabled(*frame > 0, Button::new(ic::CARET_LEFT))
        .on_hover_text(t.t("Předchozí snímek", "Previous frame"))
        .clicked()
    {
        *frame -= 1;
        *playing = None;
    }
    if ui
        .add(Slider::new(frame, 0..=last).show_value(false))
        .changed()
    {
        *playing = None;
    }
    if ui
        .add_enabled(*frame < last, Button::new(ic::CARET_RIGHT))
        .on_hover_text(t.t("Další snímek", "Next frame"))
        .clicked()
    {
        *frame += 1;
        *playing = None;
    }
}
