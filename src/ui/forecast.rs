use super::*;
use crate::forecast::{self as data, Forecast, Hour, Location, Provider};
use std::collections::BTreeMap;

impl App {
    pub(super) fn forecast_page(&mut self, ui: &mut Ui) {
        let t = self.edit.lang;
        let mut provider = self
            .cfg
            .unavailable_provider
            .is_none()
            .then_some(self.cfg.provider);
        ui.horizontal_wrapped(|ui| {
            ui.heading(t.t("Předpověď", "Forecast"));
            ui.selectable_value(&mut self.page, Page::Forecast, t.t("Pro místo", "Location"));
            ui.selectable_value(
                &mut self.page,
                Page::ForecastMaps,
                t.t("Mapy ALADIN", "ALADIN maps"),
            );
            if self.page == Page::ForecastMaps {
                ui.add_space(8.);
                ui.hyperlink_to("ČHMÚ · ALADIN", crate::aladin::SITE);
                ui.hyperlink_to("CC BY 4.0", "https://creativecommons.org/licenses/by/4.0/");
            }
        });
        if self.page == Page::ForecastMaps {
            self.aladin_page(ui);
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(t.t("Zdroj", "Source"));
            for p in [Provider::OpenMeteo, Provider::MetNorway, Provider::Aladin] {
                ui.selectable_value(&mut provider, Some(p), p.name());
            }
        });
        let Some(provider) = provider else {
            ui.label(t.t(
                "Uložený zdroj není dostupný. Vyberte zdroj předpovědi.",
                "The saved provider is unavailable. Select a forecast source.",
            ));
            return;
        };
        let mut location = self.cfg.location.clone();
        let show_editor = self.forecast.editing || (location.is_none() && !self.preview);
        if show_editor {
            panel(ui).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                if let Some(chosen) = self.forecast.location_editor(ui, t, self.preview) {
                    location = Some(chosen);
                    self.forecast.editing = false;
                }
                if (self.cfg.location.is_some() || self.preview)
                    && ui.button(t.t("Zrušit", "Cancel")).clicked()
                {
                    self.forecast.editing = false;
                }
            });
        }
        if self.cfg.unavailable_provider.is_some()
            || provider != self.cfg.provider
            || location != self.cfg.location
        {
            // Save only forecast preferences. Keep pending edits on the Settings page intact.
            let mut cfg = self.cfg.clone();
            cfg.location = location;
            cfg.provider = provider;
            cfg.unavailable_provider = None;
            match cfg.save(&self.bus.path) {
                Ok(()) => {
                    if cfg.location != self.cfg.location {
                        self.forecast = Forecast::default();
                    }
                    self.edit.location = cfg.location.clone();
                    self.edit.provider = provider;
                    self.edit.unavailable_provider = None;
                    self.cfg = cfg;
                }
                Err(e) => {
                    self.error = e.to_string();
                    return;
                }
            }
        }
        let provider = self.cfg.provider;
        let aladin = provider == Provider::Aladin;
        if self.cfg.location.is_none() && !self.preview {
            return;
        }
        let name = self
            .cfg
            .location
            .as_ref()
            .map(Location::label)
            .unwrap_or_else(|| t.t("Ukázkové místo", "Sample location").into());
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!("{}  {name}", ic::MAP_PIN));
            if !show_editor && ui.button(t.t("Změnit místo", "Change location")).clicked() {
                self.forecast.editing = true;
                if let Some(loc) = &self.cfg.location {
                    let (lat, lon) = loc.coords();
                    self.forecast.lat = lat.to_string();
                    self.forecast.lon = lon.to_string();
                }
            }
            ui.colored_label(muted(ui), LOCAL_TZ.name());
        });
        let at = now();
        let feed = &mut self.forecast.sources[provider as usize];
        feed.poll(ui.ctx());
        if self.preview {
            ui.colored_label(
                muted(ui),
                t.t(
                    "Ukázková předpověď • bez připojení",
                    "Sample forecast • offline",
                ),
            );
            feed.data.get_or_insert_with(|| data::sample(at, provider));
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.hyperlink_to(provider.name(), provider.site());
                ui.hyperlink_to("CC BY 4.0", "https://creativecommons.org/licenses/by/4.0/");
                if feed.updated > 0 {
                    ui.colored_label(
                        muted(ui),
                        format!(
                            "{}  {}",
                            t.t("Načteno", "Fetched"),
                            format_time(feed.updated, "%d. %m. %H:%M")
                        ),
                    );
                }
                if feed.loading() {
                    ui.spinner();
                }
            });
            let retry = feed.failed
                && ui
                    .horizontal_wrapped(|ui| {
                        ui.colored_label(
                            ui.visuals().error_fg_color,
                            if aladin {
                                t.t("ALADIN nemá pro toto místo dostupná data. Zkuste jiný zdroj nebo opakujte později.",
                                    "ALADIN data unavailable for this location. Choose another source or retry later.")
                            } else {
                                t.t("Předpověď se nepodařilo načíst.", "Forecast refresh failed.")
                            },
                        );
                        ui.button(t.t("Zkusit znovu", "Retry")).clicked()
                    })
                    .inner;
            if (retry || feed.due(3600))
                && let Some(loc) = self.cfg.location.clone()
            {
                feed.load(move || provider.fetch(&loc));
                ui.ctx().request_repaint();
            }
        }
        let Some(hours) = &feed.data else { return };
        let mut dates = BTreeMap::<NaiveDate, Vec<&Hour>>::new();
        for hour in hours
            .iter()
            .filter(|h| h.ts >= at / 3600 * 3600)
            .take(if aladin { 73 } else { 48 })
        {
            if let Some(dt) = local_time(hour.ts) {
                dates.entry(dt.date_naive()).or_default().push(hour);
            }
        }
        let Some(first) = dates.keys().next().copied() else {
            ui.label(t.t(
                "Pro následující hodiny nejsou dostupná data.",
                "No data for the coming hours.",
            ));
            return;
        };
        let mut day = self
            .forecast
            .day
            .filter(|d| dates.contains_key(d))
            .unwrap_or(first);
        ui.horizontal_wrapped(|ui| {
            for (date, rows) in &dates {
                let min = rows.iter().map(|h| h.temp).fold(f64::INFINITY, f64::min);
                let max = rows
                    .iter()
                    .map(|h| h.temp)
                    .fold(f64::NEG_INFINITY, f64::max);
                let temp = if min == max {
                    t.number(min, 1)
                } else {
                    format!("{} – {}", t.number(min, 1), t.number(max, 1))
                };
                let label = format!("{}    {temp} °C", date.format("%d. %m."));
                ui.selectable_value(&mut day, *date, label);
            }
        });
        self.forecast.day = Some(day);
        panel(ui).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.;
            let labels = [
                t.t("Čas", "Time"),
                t.t("Teplota", "Temperature"),
                if aladin {
                    t.t("Intenzita srážek", "Precipitation rate")
                } else {
                    t.t("Srážky za 1 h", "Precipitation (1 h)")
                },
                t.t("Vítr", "Wind"),
                t.t("Oblačnost", "Cloud cover"),
            ];
            ui.columns(5, |cols| {
                for (col, label) in cols.iter_mut().zip(labels) {
                    col.colored_label(muted(col), label);
                }
            });
            ui.separator();
            // Distinguish the repeated 02:00 when Prague switches back to standard time.
            let clock = if day_bounds(day).is_some_and(|(start, end)| end - start >= DAY) {
                "%H:%M %Z"
            } else {
                "%H:%M"
            };
            for hour in &dates[&day] {
                ui.columns(5, |cols| {
                    let value = |v: Option<f64>, digits, unit: &str| {
                        v.map(|n| format!("{} {unit}", t.number(n, digits)))
                            .unwrap_or_else(|| "—".into())
                    };
                    cols[0].label(format_time(hour.ts, clock));
                    cols[1].strong(format!("{} °C", t.number(hour.temp, 1)));
                    let wet = hour.rain.is_some_and(|r| r > 0.);
                    let color = if wet {
                        accent(&cols[2])
                    } else {
                        muted(&cols[2])
                    };
                    cols[2].colored_label(
                        color,
                        value(hour.rain, 1, if aladin { "mm/h" } else { "mm" }),
                    );
                    cols[3].label(value(hour.wind_ms.map(|v| v * 3.6), 1, "km/h"));
                    cols[4].label(value(hour.clouds, 0, "%"));
                });
            }
        });
    }
}

impl Forecast {
    fn location_editor(&mut self, ui: &mut Ui, t: Lang, preview: bool) -> Option<Location> {
        let mut chosen = None;
        title(
            ui,
            ic::MAP_PIN,
            t.t("Místo předpovědi", "Forecast location"),
        );
        self.matches.poll(ui.ctx());
        if !preview {
            ui.horizontal_wrapped(|ui| {
                let field = ui.add(
                    TextEdit::singleline(&mut self.query)
                        .hint_text(t.t("Město nebo obec", "City or town"))
                        .desired_width(240.),
                );
                if field.changed() {
                    self.matches = Default::default();
                }
                let enabled = self.query.trim().chars().count() >= 2 && !self.matches.loading();
                if ui
                    .add_enabled(enabled, Button::new(t.t("Hledat", "Search")))
                    .clicked()
                    || (enabled && field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)))
                {
                    let query = self.query.trim().to_owned();
                    self.matches.load(move || data::search(query, t));
                    ui.ctx().request_repaint();
                }
                if self.matches.loading() {
                    ui.spinner();
                }
                ui.hyperlink_to(
                    "Open-Meteo / GeoNames",
                    "https://open-meteo.com/en/docs/geocoding-api",
                );
            });
            if self.matches.failed {
                ui.label(t.t("Hledání se nezdařilo.", "Search failed."));
            }
            if let Some(results) = &self.matches.data {
                if results.is_empty() {
                    ui.label(t.t("Žádné výsledky.", "No results."));
                }
                for loc in results {
                    if ui.button(loc.label()).clicked() {
                        chosen = Some(loc.clone());
                    }
                }
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(t.t("Zeměpisná šířka", "Latitude"));
            ui.add(TextEdit::singleline(&mut self.lat).desired_width(105.));
            ui.label(t.t("Zeměpisná délka", "Longitude"));
            ui.add(TextEdit::singleline(&mut self.lon).desired_width(105.));
            if primary(ui, t.t("Použít souřadnice", "Use coordinates")).clicked() {
                let number = |s: &str| s.trim().replace(',', ".").parse::<f64>().ok();
                chosen = number(&self.lat)
                    .zip(number(&self.lon))
                    .and_then(|(lat, lon)| Location::new(String::new(), lat, lon));
                self.invalid = chosen.is_none();
            }
        });
        if self.invalid {
            ui.colored_label(
                ui.visuals().error_fg_color,
                t.t(
                    "Šířka musí být od −90 do 90°, délka od −180 do 180°.",
                    "Latitude must be −90 to 90°, longitude −180 to 180°.",
                ),
            );
        }
        if !preview {
            ui.colored_label(muted(ui),t.t("Název místa hledá Open-Meteo. Vybraný zdroj předpovědi obdrží souřadnice.",
                "Open-Meteo looks up place names. Your selected provider receives the coordinates."));
        }
        chosen
    }
}
