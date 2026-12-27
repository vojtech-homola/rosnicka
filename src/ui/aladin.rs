use super::*;
use crate::aladin::{BASE, Catalog, LAYERS, Layer};

impl App {
    pub(super) fn aladin_page(&mut self, ui: &mut Ui) {
        let t = self.edit.lang;
        let viewer = &mut self.aladin;
        let mut requested = None;
        let mut reload = false;
        let catalog = &mut viewer.catalog;
        catalog.poll(ui.ctx());
        ui.horizontal_wrapped(|ui| {
            ui.label(t.t("Vrstva", "Layer"));
            ComboBox::from_id_salt("aladin-layer")
                .width(244.)
                .height(385.)
                .selected_text(LAYERS[viewer.layer].label(t))
                .show_ui(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.;
                    for (i, layer) in LAYERS.iter().enumerate() {
                        if ui
                            .selectable_value(&mut viewer.layer, i, layer.label(t))
                            .changed()
                        {
                            viewer.playing = None;
                        }
                    }
                });
            if let Some(data) = &catalog.data {
                let mut run = data.issued;
                let label = |ts| format_time(ts, "%d. %m.  %H:%M %Z");
                ui.label(t.t("Běh modelu", "Model run"));
                ui.add_enabled_ui(!catalog.loading(), |ui| {
                    ComboBox::from_id_salt("aladin-run")
                        .selected_text(label(run))
                        .show_ui(ui, |ui| {
                            for &ts in &data.runs {
                                ui.selectable_value(&mut run, ts, label(ts));
                            }
                        });
                });
                requested = (run != data.runs[0]).then_some(run);
                reload = run != data.issued;
                if reload {
                    viewer.playing = None;
                }
            }
            if !self.preview {
                reload |= ui
                    .add_enabled(
                        catalog.due(30) || (catalog.failed && !catalog.loading()),
                        Button::new(format!(
                            "{}  {}",
                            ic::ARROW_CLOCKWISE,
                            t.t("Obnovit", "Refresh")
                        )),
                    )
                    .clicked();
                if catalog.loading() {
                    ui.spinner();
                }
            }
        });
        if self.preview {
            panel(ui).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                title(
                    ui,
                    ic::GLOBE,
                    t.t("Ukázka bez připojení", "Offline preview"),
                );
                ui.label(t.t(
                    "Předpovědní mapy ČHMÚ se načítají v běžném režimu.",
                    "ČHMÚ forecast maps load in normal mode.",
                ));
            });
            return;
        }
        if reload || catalog.due(1800) {
            viewer.images.clear_failures();
            catalog.load(move || Catalog::fetch(requested));
            ui.ctx().request_repaint();
        }
        if catalog.failed {
            ui.colored_label(
                ui.visuals().error_fg_color,
                t.t(
                    "Seznam map se nepodařilo aktualizovat.",
                    "Could not refresh the map list.",
                ),
            );
        }
        let Some(data) = &catalog.data else {
            return;
        };
        let layer = LAYERS[viewer.layer];
        let Some(frames) = data.frames.get(layer.0) else {
            ui.label(t.t(
                "Pro tento běh nejsou mapy k dispozici.",
                "No maps for this model run.",
            ));
            return;
        };
        let target = viewer.valid.unwrap_or_else(now);
        let last = frames.len() - 1;
        let initial = frames
            .iter()
            .position(|f| f.valid >= target)
            .unwrap_or(last);
        let mut frame = initial;
        let images = &mut viewer.images;
        images.poll(ui.ctx());
        let next = &frames[(frame + 1) % frames.len()].path;
        // Hold the current map until the next image has loaded during playback.
        let ready = images.get(&frames[frame].path).is_some()
            && (images.get(next).is_some() || images.failed(next));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().slider_width = (ui.available_width() - 540.).clamp(110., 360.);
            maps::timeline(ui, t, &mut frame, last, &mut viewer.playing, ready);
            let valid = frames[frame].valid;
            let lead = (valid - data.issued) / 3600;
            let time = ui.strong(format!(
                "{}  ·  +{lead} h",
                format_time(valid, "%d. %m. %Y   %H:%M %Z")
            ));
            if layer.precipitation() {
                time.on_hover_text(t.t(
                    "Čas označuje konec období, za které se srážky sčítají.",
                    "Time marks the end of the precipitation accumulation period.",
                ));
            }
            if data.issued != data.runs[0] || now() - data.issued > 12 * 3600 {
                ui.colored_label(ui.visuals().warn_fg_color, t.t("Starší běh", "Older run"));
            }
        });
        let selected = &frames[frame];
        // Follow the clock until the user picks a time. Switching to a sparse
        // layer and back should restore the original time.
        if frame != initial || viewer.playing.is_some() {
            viewer.valid = Some(selected.valid);
        }
        let path = &selected.path;
        if images.failed(path) || (layer.precipitation() && images.failed(BASE)) {
            viewer.playing = None;
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    t.t("Mapu se nepodařilo načíst.", "Could not load the map."),
                );
                if ui.button(t.t("Zkusit znovu", "Retry")).clicked() {
                    images.clear_failures();
                    ui.ctx().request_repaint();
                }
            });
        } else {
            images.request(ui.ctx(), path);
            if layer.precipitation() {
                images.request(ui.ctx(), BASE);
            }
            if viewer.playing.is_some() {
                images.request(ui.ctx(), &frames[(frame + 1) % frames.len()].path);
            }
            let aspect = 700. / 442.;
            let height = (ui.ctx().content_rect().height() - 270.).clamp(270., 630.);
            let width = ui.available_width().min(height * aspect);
            let size = vec2(width, width / aspect);
            ui.vertical_centered(|ui| {
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                let Some(texture) = images.get(path) else {
                    ui.put(
                        Rect::from_center_size(rect.center(), Vec2::splat(28.)),
                        Spinner::new(),
                    );
                    return;
                };
                let uv = Rect::from_min_max(Pos2::ZERO, pos2(1., 1.));
                ui.painter().rect_filled(rect, 0., WHITE);
                if layer.precipitation()
                    && let Some(base) = images.get(BASE)
                {
                    ui.painter().image(base.id(), rect, uv, WHITE);
                }
                ui.painter().image(texture.id(), rect, uv, WHITE);
            });
        }
        legend(ui, t, layer, selected.valid);
    }
}

fn temperature_periods(valid: i64) -> String {
    // The model's Tmin period ends at 06 UTC and Tmax ends at 18 UTC.
    // Convert each boundary separately in case the clocks change overnight.
    let morning = valid.div_euclid(DAY) * DAY + 6 * 3600;
    let at = |ts| format_time(ts, "%H:%M %Z");
    let start = at(morning - 12 * 3600);
    let middle = at(morning);
    let end = at(morning + 12 * 3600);
    format!("Tmin  {start} – {middle}    ·    Tmax  {middle} – {end}")
}

fn legend(ui: &mut Ui, t: Lang, layer: Layer, valid: i64) {
    if layer.precipitation() {
        // Precipitation bands in the ČHMÚ map key (mm).
        let colors = [
            ("0.1", 0x380071),
            ("0.3", 0x3000aa),
            ("0.6", 0x0000ff),
            ("1", 0x006dc3),
            ("2", 0x00a200),
            ("4", 0x00be00),
            ("6", 0x34db00),
            ("10", 0x9edf00),
            ("15", 0xe3df00),
            ("20", 0xffb200),
            ("30", 0xff8600),
            ("40", 0xff5900),
            ("60", 0xff0000),
            ("80", 0xa20000),
            ("100", 0xffffff),
            (">150", 0x960096),
        ];
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            let width = ((ui.available_width() - 44.) / colors.len() as f32).clamp(34., 52.);
            let available = ui.available_width();
            ui.add_space(((available - width * colors.len() as f32 - 34.) / 2.).max(0.));
            ui.label("mm  ").on_hover_text(t.t(
                "Šrafy značí sněžení nebo déšť se sněhem.",
                "Hatching shows snow or a mix of rain and snow.",
            ));
            for (value, color) in colors {
                let (rect, _) = ui.allocate_exact_size(vec2(width, 28.), Sense::hover());
                let fill = C::from_rgb((color >> 16) as u8, (color >> 8) as u8, color as u8);
                ui.painter()
                    .rect_filled(Rect::from_min_size(rect.min, vec2(width, 9.)), 0., fill);
                let label = if t == Lang::Cs {
                    value.replace('.', ",")
                } else {
                    value.to_owned()
                };
                ui.painter().text(
                    rect.center_bottom(),
                    Align2::CENTER_BOTTOM,
                    label,
                    FontId::proportional(13.),
                    ui.visuals().text_color(),
                );
            }
        });
    } else if layer.0 == "Txn" {
        ui.colored_label(muted(ui), temperature_periods(valid));
    } else {
        let caption = match layer.0 {
            "W" => t.t(
                "Vítr v m/s • modré izobary v hPa • červeně nárazy nad 15 m/s",
                "Wind in m/s • blue pressure contours in hPa • red shows gusts over 15 m/s",
            ),
            "C" => t.t(
                "Černá znamená jasno, bílá zataženo.",
                "Black means clear skies, white means overcast.",
            ),
            "Cl" | "Cm" | "Ch" => t.t(
                "Černá znamená jasno, barva značí oblačnost ve vybrané hladině.",
                "Black means clear skies. Colour shows clouds at the selected level.",
            ),
            "V" => t.t(
                "Rozptylové podmínky • pod 1 100 nepříznivé • od 3 000 dobré",
                "Dispersion conditions • poor below 1,100 • good from 3,000",
            ),
            "H" => t.t(
                "Červená značí vlhkost pod 30 %, bílá nad 98 %.",
                "Red marks humidity below 30%, white above 98%.",
            ),
            _ => t.t(
                "Čísla na mapě udávají teplotu ve vybraných bodech modelu.",
                "Numbers show the temperature at selected model grid points.",
            ),
        };
        ui.colored_label(muted(ui), caption);
    }
}
