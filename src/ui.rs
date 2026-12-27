mod aladin;
mod forecast;
mod health;
pub(crate) use health::Health;
mod maps;
use crate::{
    App, Page,
    db::{self, DAY},
    sd,
    settings::Appearance,
    weather::*,
    worker::Event,
};
use chrono::{DateTime, NaiveDate, TimeZone};
use eframe::egui::{Color32 as C, *};
use egui_phosphor::regular as ic;
use egui_plot::{GridMark, HoverPosition, Line, Plot, Points};

const INK: C = C::from_rgb(19, 48, 53);
const TEAL: C = C::from_rgb(6, 123, 110);
const MINT: C = C::from_rgb(144, 236, 190);
const WHITE: C = C::WHITE;

impl From<Appearance> for ThemePreference {
    fn from(theme: Appearance) -> Self {
        match theme {
            Appearance::System => Self::System,
            Appearance::Dark => Self::Dark,
            Appearance::Light => Self::Light,
        }
    }
}

pub fn setup(ctx: &Context, preference: Appearance) {
    let mut fonts = FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    ctx.set_fonts(fonts);
    for theme in [Theme::Light, Theme::Dark] {
        ctx.style_mut_of(theme, |s| {
            s.spacing.item_spacing = vec2(10., 10.);
            s.spacing.button_padding = vec2(12., 7.);
            s.spacing.interact_size.y = 30.;
            for (kind, size) in [
                (TextStyle::Small, 12.),
                (TextStyle::Body, 15.),
                (TextStyle::Button, 15.),
                (TextStyle::Heading, 25.),
            ] {
                s.text_styles.insert(kind, FontId::proportional(size));
            }
            let dark = theme == Theme::Dark;
            let v = &mut s.visuals;
            v.extreme_bg_color = if dark {
                C::from_rgb(12, 26, 30)
            } else {
                C::from_rgb(238, 244, 243)
            };
            v.panel_fill = if dark {
                C::from_rgb(15, 28, 33)
            } else {
                C::from_rgb(241, 246, 245)
            };
            v.window_fill = if dark { C::from_rgb(26, 43, 48) } else { WHITE };
            v.override_text_color = Some(if dark {
                C::from_rgb(227, 240, 240)
            } else {
                INK
            });
            v.selection.bg_fill = if dark {
                C::from_rgb(31, 92, 90)
            } else {
                C::from_rgb(204, 238, 226)
            };
            v.widgets.inactive.weak_bg_fill = if dark {
                C::from_rgb(47, 65, 68)
            } else {
                C::from_rgb(229, 237, 236)
            };
            v.widgets.hovered.weak_bg_fill = if dark {
                C::from_rgb(54, 85, 81)
            } else {
                C::from_rgb(215, 230, 226)
            };
        });
    }
    ctx.options_mut(|options| options.fallback_theme = Theme::Light);
    ctx.set_theme(preference);
}
fn nav(ui: &mut Ui, active: bool, icon: &str, name: &str) -> bool {
    ui.add(
        Button::new(format!("{icon}  {name}"))
            .frame_when_inactive(active)
            .selected(active)
            .corner_radius(8),
    )
    .clicked()
}

fn muted(ui: &Ui) -> C {
    if ui.visuals().dark_mode {
        C::from_rgb(158, 183, 187)
    } else {
        C::from_rgb(83, 111, 118)
    }
}
fn accent(ui: &Ui) -> C {
    if ui.visuals().dark_mode { MINT } else { TEAL }
}
fn panel(ui: &Ui) -> Frame {
    Frame::new()
        .fill(ui.visuals().window_fill)
        .corner_radius(14)
        .inner_margin(18)
}
fn primary(ui: &mut Ui, text: impl Into<String>) -> Response {
    ui.add(
        Button::new(RichText::new(text).color(WHITE))
            .fill(TEAL)
            .corner_radius(8),
    )
}
fn title(ui: &mut Ui, icon: &str, label: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(icon).size(23.).color(accent(ui)));
        ui.label(RichText::new(label).size(19.).strong());
    });
}

struct Group {
    title: &'static str,
    icon: &'static str,
    keys: &'static [&'static str],
}

// Each row pairs the outdoor reading with its indoor counterpart, if one exists.
fn climate_rows(t: Lang) -> [(&'static str, &'static str, Option<&'static str>); 7] {
    [
        (t.t("Teplota", "Temperature"), "tempf", Some("tempinf")),
        (t.t("Vlhkost", "Humidity"), "humidity", Some("humidityin")),
        (
            t.t("Pocitová teplota", "Feels like"),
            "feelslike",
            Some("infeelslike"),
        ),
        (
            t.t("Rosný bod", "Dew point"),
            "dewpoint",
            Some("indewpoint"),
        ),
        (
            t.t("Zdánlivá teplota", "Apparent temp."),
            "apptemp",
            Some("inapptemp"),
        ),
        (t.t("Ochlazení větrem", "Wind chill"), "windchill", None),
        (
            t.t("Deficit tlaku par", "Vapour pressure deficit"),
            "vpd",
            None,
        ),
    ]
}

fn overview_groups(t: Lang) -> [Group; 6] {
    [
        Group {
            title: t.t("Vítr", "Wind"),
            icon: ic::WIND,
            keys: &[
                "windspeedmph",
                "winddir",
                "windgustmph",
                "maxdailygust",
                "winddir_avg10m",
            ],
        },
        Group {
            title: t.t("Srážky", "Rainfall"),
            icon: ic::CLOUD_RAIN,
            keys: &[
                "dailyrainin",
                "rainratein",
                "eventrainin",
                "hourlyrainin",
                "rain24hin",
                "weeklyrainin",
                "monthlyrainin",
                "yearlyrainin",
                "totalrainin",
            ],
        },
        Group {
            title: t.t("Tlak vzduchu", "Air pressure"),
            icon: ic::GAUGE,
            keys: &["baromrelin", "baromabsin"],
        },
        Group {
            title: t.t("Slunce a UV", "Sun and UV"),
            icon: ic::SUN,
            keys: &["solarradiation", "uv"],
        },
        Group {
            title: t.t("Piezoelektrický srážkoměr", "Piezo rain gauge"),
            icon: ic::DROP,
            keys: &[
                "drain_piezo",
                "rrain_piezo",
                "erain_piezo",
                "hrain_piezo",
                "rain24_piezo",
                "wrain_piezo",
                "mrain_piezo",
                "yrain_piezo",
            ],
        },
        Group {
            title: t.t("Baterie", "Batteries"),
            icon: ic::BATTERY_HIGH,
            keys: &["wh65batt", "wh69batt", "wh90batt"],
        },
    ]
}

fn reading_value(m: Metric, t: Lang, value: f64) -> String {
    match m.unit {
        "0/1" if value == 0. => t.t("Ne", "No").into(),
        "0/1" => t.t("Ano", "Yes").into(),
        "" | "°" => format!("{}{}", m.format(t, value), m.unit),
        _ => format!("{} {}", m.format(t, value), m.unit),
    }
}

fn metric_color(ui: &Ui, m: Metric) -> C {
    match m.unit {
        "mm" | "mm/h" | "%" => C::from_rgb(52, 132, 205),
        "W/m²" | "" => C::from_rgb(211, 137, 26),
        "hPa" => C::from_rgb(150, 115, 209),
        _ => accent(ui),
    }
}
fn weather_icon(m: Metric) -> &'static str {
    match m.unit {
        "mm" | "mm/h" => ic::CLOUD_RAIN,
        "%" | "kPa" => ic::DROP,
        "hPa" => ic::GAUGE,
        "°" => ic::COMPASS,
        "km/h" => ic::WIND,
        "°C" => ic::THERMOMETER,
        "V" | "0/1" => ic::LIGHTNING,
        _ => ic::SUN,
    }
}
fn local_time(t: i64) -> Option<DateTime<chrono_tz::Tz>> {
    DateTime::from_timestamp(t, 0).map(|d| d.with_timezone(&LOCAL_TZ))
}

fn format_time(t: i64, fmt: &str) -> String {
    local_time(t)
        .map(|d| d.format(fmt).to_string())
        .unwrap_or_default()
}

// History queries include both endpoints. A Prague calendar day can last 23 or 25 hours.
fn day_bounds(day: NaiveDate) -> Option<(i64, i64)> {
    let midnight = |date: NaiveDate| {
        Some(
            LOCAL_TZ
                .from_local_datetime(&date.and_hms_opt(0, 0, 0)?)
                .single()?
                .timestamp(),
        )
    };
    Some((midnight(day)?, midnight(day.succ_opt()?)? - 1))
}

impl App {
    pub fn content(&mut self, root: &mut Ui) {
        let t = self.edit.lang;
        CentralPanel::default()
            .frame(Frame::new().fill(root.visuals().panel_fill))
            .show(root, |ui| {
                Frame::new()
                    .fill(ui.visuals().window_fill)
                    .inner_margin(Margin::symmetric(20, 12))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.image((self.brand.id(), vec2(36., 36.)));
                            let compact = ui.available_width() < 850.;
                            if !compact {
                                ui.label(RichText::new("Rosnička").size(23.).strong());
                                ui.add_space(22.);
                            } else {
                                ui.spacing_mut().button_padding.x = 8.;
                                ui.spacing_mut().item_spacing.x = 6.;
                            }
                            for (page, icon, name) in [
                                (Page::Overview, ic::CLOUD_SUN, t.t("Přehled", "Overview")),
                                (Page::History, ic::CHART_LINE, t.t("Grafy", "History")),
                                (
                                    Page::Forecast,
                                    ic::SUN_HORIZON,
                                    t.t("Předpověď", "Forecast"),
                                ),
                                (Page::Radar, ic::CLOUD_RAIN, "Radar"),
                                (Page::Satellite, ic::GLOBE, t.t("Satelit", "Satellite")),
                            ] {
                                let active = self.page == page
                                    || (page == Page::Forecast && self.page == Page::ForecastMaps);
                                if nav(ui, active, icon, name) {
                                    self.page = page;
                                }
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let name = if self.updater.available() {
                                    t.t("Nastavení •", "Settings •")
                                } else {
                                    t.t("Nastavení", "Settings")
                                };
                                let active = matches!(self.page, Page::Settings | Page::Database);
                                if nav(ui, active, ic::GEAR_SIX, name) {
                                    self.page = Page::Settings;
                                }
                            });
                        });
                    });
                ScrollArea::vertical()
                    .id_salt(self.page as usize)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        Frame::new()
                            .inner_margin(Margin::symmetric(24, 18))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                if !self.error.is_empty() || !self.notice.is_empty() {
                                    ui.horizontal_wrapped(|ui| {
                                        if ui.small_button("×").clicked() {
                                            self.error.clear();
                                            self.notice.clear();
                                        }
                                        if !self.error.is_empty() {
                                            ui.colored_label(
                                                ui.visuals().error_fg_color,
                                                &self.error,
                                            );
                                        } else {
                                            ui.colored_label(accent(ui), &self.notice);
                                        }
                                    });
                                }
                                if self.storage.switching() {
                                    ui.horizontal(|ui| {
                                        ui.spinner();
                                        ui.label(t.t("Přepínám databázi…", "Switching database…"));
                                    });
                                    return;
                                }
                                match self.page {
                                    Page::Overview => self.overview(ui),
                                    Page::History => self.history(ui),
                                    Page::Forecast | Page::ForecastMaps => self.forecast_page(ui),
                                    Page::Radar | Page::Satellite => self.map_page(ui),
                                    Page::Database | Page::Settings => self.settings(ui),
                                }
                            });
                    });
            });
    }
    fn choose(&mut self, index: usize, latest: i64) {
        self.query.metric = index;
        self.clear_date();
        // An imported or inactive sensor may have no readings in the live range.
        self.query.end = if self.query.span > 0 && latest < now() - self.query.span {
            latest
        } else {
            0
        };
        self.page = Page::History;
        self.refresh();
    }
    fn overview(&mut self, ui: &mut Ui) {
        let t = self.edit.lang;
        let empty = self.view.latest.is_empty();
        let archived = self
            .view
            .archived()
            .map(|(i, _, ts)| (i, ts))
            .max_by_key(|&(_, ts)| ts);
        let latest = self
            .view
            .latest
            .values()
            .map(|s| s.ts)
            .max()
            .or_else(|| archived.map(|(_, ts)| ts));
        ui.horizontal(|ui| {
            ui.heading(t.t("Počasí u vás", "Your weather"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(ts) = latest {
                    ui.colored_label(
                        muted(ui),
                        format!(
                            "{}    {}",
                            t.t("Poslední měření", "Latest reading"),
                            format_time(ts, "%d. %m. %Y    %H:%M:%S")
                        ),
                    );
                } else {
                    ui.colored_label(
                        muted(ui),
                        t.t("Čekám na první měření", "Waiting for first reading"),
                    );
                }
            });
        });
        if empty {
            if let Some((index, last)) = archived {
                if ui
                    .button(t.t("Zobrazit archivovaná měření", "View archived measurements"))
                    .clicked()
                {
                    self.choose(index, last);
                }
                return;
            }
            self.welcome(ui);
            return;
        }
        let columns = (ui.available_width() / 335.).floor().clamp(1., 3.) as usize;
        ui.spacing_mut().item_spacing = vec2(16., 16.);
        ui.columns(columns, |columns| {
            self.climate_panel(&mut columns[0]);
            for group in overview_groups(t) {
                let readings: Vec<_> = group
                    .keys
                    .iter()
                    .filter_map(|key| self.reading(key))
                    .collect();
                if readings.is_empty() {
                    continue;
                }
                // Place each group intact in the shortest column.
                let ui = columns
                    .iter_mut()
                    .min_by(|a, b| a.min_size().y.total_cmp(&b.min_size().y))
                    .unwrap();
                self.reading_group(ui, &group, &readings);
            }
        });
    }

    fn reading(&self, key: &str) -> Option<(usize, Sample)> {
        let sample = *self.view.latest.get(key)?;
        let index = METRICS.iter().position(|m| m.key == key)?;
        Some((index, sample))
    }

    fn climate_panel(&mut self, ui: &mut Ui) {
        let t = self.edit.lang;
        let rows: Vec<_> = climate_rows(t)
            .into_iter()
            .filter_map(|(name, outside, inside)| {
                let pair = [
                    self.reading(outside),
                    inside.and_then(|key| self.reading(key)),
                ];
                pair.iter()
                    .any(Option::is_some)
                    .then_some((name, outside == "tempf", pair))
            })
            .collect();
        if rows.is_empty() {
            return;
        }

        let headings = [t.t("Venku", "Outdoors"), t.t("Uvnitř", "Indoors")];
        let visible = [0, 1].map(|i| rows.iter().any(|(_, _, pair)| pair[i].is_some()));
        panel(ui)
            .inner_margin(Margin::symmetric(10, 12))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                ui.spacing_mut().button_padding = vec2(3., 4.);
                let width = ui.available_width();
                let cell = (width * 0.29).clamp(90., 110.);
                let label = width - cell * visible.iter().filter(|&&v| v).count() as f32;
                ui.horizontal(|ui| {
                    ui.allocate_ui(vec2(label, 30.), |ui| {
                        ui.set_width(label);
                        ui.add_space(10.);
                        ui.label(RichText::new(ic::THERMOMETER).size(24.).color(accent(ui)));
                        ui.add_space(8.);
                        ui.label(RichText::new(t.t("Vzduch", "Air")).size(19.).strong());
                    });
                    for (title, show) in headings.into_iter().zip(visible) {
                        if show {
                            ui.add_sized(
                                [cell, 30.],
                                Label::new(RichText::new(title).size(17.).strong()),
                            );
                        }
                    }
                });
                ui.add_space(6.);
                for (name, temperature, pair) in rows {
                    let height = if temperature { 46. } else { 37. };
                    ui.horizontal(|ui| {
                        ui.allocate_ui(vec2(label, height), |ui| {
                            ui.set_width(label);
                            ui.add_space(12.);
                            ui.add(Label::new(RichText::new(name).color(muted(ui))).wrap());
                        });
                        for (reading, show) in pair.into_iter().zip(visible) {
                            if !show {
                                continue;
                            }
                            if let Some((index, sample)) = reading {
                                let size = if temperature { 23. } else { 18. };
                                self.climate_value(ui, index, sample, vec2(cell, height), size);
                            } else {
                                ui.add_space(cell);
                            }
                        }
                    });
                }
            });
    }

    fn climate_value(&mut self, ui: &mut Ui, index: usize, sample: Sample, cell: Vec2, size: f32) {
        let t = self.edit.lang;
        let m = METRICS[index];
        let value = reading_value(m, t, sample.value);
        let button = Button::new(RichText::new(&value).size(size))
            .frame_when_inactive(false)
            .corner_radius(7);
        let response = ui.add_sized(cell, button);
        response.widget_info(|| {
            WidgetInfo::labeled(Role::Button, true, format!("{} {value}", m.name(t)))
        });
        self.open_reading(response, index, sample);
    }

    fn open_reading(&mut self, response: Response, index: usize, sample: Sample) {
        let t = self.edit.lang;
        if response
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_ui(|ui| {
                ui.label(METRICS[index].name(t));
                ui.label(format_time(sample.ts, "%d. %m. %Y %H:%M:%S"));
                ui.label(t.t("Otevřít graf", "Open chart"));
            })
            .clicked()
        {
            self.choose(index, sample.ts);
        }
    }

    fn reading_group(&mut self, ui: &mut Ui, group: &Group, readings: &[(usize, Sample)]) {
        let t = self.edit.lang;
        let color = metric_color(ui, METRICS[readings[0].0]);
        panel(ui)
            .inner_margin(Margin::symmetric(10, 12))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(8., 0.);
                ui.horizontal(|ui| {
                    ui.add_space(10.);
                    ui.label(RichText::new(group.icon).size(24.).color(color));
                    ui.label(RichText::new(group.title).size(19.).strong());
                });
                ui.add_space(6.);
                for &(index, sample) in readings {
                    let m = METRICS[index];
                    let prominent = matches!(m.key, "windspeedmph" | "dailyrainin");
                    let value = reading_value(m, t, sample.value);
                    let button = Button::new(RichText::new(m.name(t)).color(muted(ui)))
                        .right_text(RichText::new(value).size(if prominent { 26. } else { 18. }))
                        .frame_when_inactive(false)
                        .corner_radius(7)
                        .min_size(vec2(
                            ui.available_width(),
                            if prominent { 46. } else { 37. },
                        ));
                    self.open_reading(ui.add(button), index, sample);
                }
            });
    }

    fn welcome(&mut self, ui: &mut Ui) {
        let t = self.edit.lang;
        Frame::new().fill(INK).corner_radius(18).inner_margin(28).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.image((self.brand.id(), vec2(78., 78.)));
                ui.add_space(10.);
                ui.vertical(|ui| {
                    ui.label(RichText::new(t.t("Začněte se svou stanicí", "Connect your station")).size(28.).color(WHITE));
                    ui.label(
                        RichText::new(t.t(
                            "Měření zůstanou v tomto počítači. Začněte příjmem ze stanice nebo načtěte historii.",
                            "Your observations stay on this PC. Start the receiver or bring in your history.",
                        ))
                        .color(MINT),
                    );
                });
            });
            ui.add_space(12.);
            ui.horizontal(|ui| {
                if ui.add(Button::new(RichText::new(t.t("Nastavit příjem", "Set up receiver")).color(INK)).fill(MINT)).clicked() {
                    self.page = Page::Settings;
                }
                if !self.preview
                    && ui.add(Button::new(RichText::new(t.t("Otevřít ukázku", "Open sample dashboard")).color(WHITE)).fill(C::from_rgb(39, 81, 86))).clicked()
                    && let Err(e) = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).arg("--preview").spawn())
                {
                    self.error = e.to_string();
                }
            });
        });
        for (icon, name, detail, page) in [
            (
                ic::BROADCAST,
                t.t("Stanice v místní síti", "Station on your network"),
                t.t(
                    "Zapněte místní příjem a nastavte v konzoli vlastní server s protokolem Ecowitt.",
                    "Enable the local receiver and configure the console's custom server in Ecowitt mode.",
                ),
                Page::Settings,
            ),
            (
                ic::CLOUD,
                t.t("Historie z Ecowitt", "Ecowitt history"),
                t.t("Doplňte chybějící měření z doby, kdy byl počítač vypnutý.", "Recover missing readings from when your PC was off."),
                Page::Settings,
            ),
            (
                ic::HARD_DRIVE,
                t.t("Záloha z karty SD", "SD card backup"),
                t.t("Vyberte soubory CSV a prohlédněte si data před importem.", "Choose CSV files and preview the readings before importing."),
                Page::Database,
            ),
        ] {
            panel(ui).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                title(ui, icon, name);
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(muted(ui), detail);
                    if ui.link(t.t("Otevřít ›", "Open ›")).clicked() {
                        self.page = page;
                    }
                });
            });
        }
    }
}
fn extremes(s: &[db::Point]) -> Option<(f64, f64)> {
    let first = s.first()?.value;
    Some(
        s.iter()
            .fold((first, first), |(a, b), s| (a.min(s.value), b.max(s.value))),
    )
}

// Never truncate an archive, its sidecars or an existing file via an alias.
fn save_chart(
    path: &std::path::Path,
    key: &str,
    unit: &str,
    points: &[db::Point],
) -> anyhow::Result<()> {
    anyhow::ensure!(
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("csv")),
        "Vyberte soubor CSV / Choose a CSV file"
    );
    let mut tmp =
        tempfile::NamedTempFile::new_in(path.parent().ok_or_else(|| anyhow::anyhow!("CSV path"))?)?;
    export_chart(&mut tmp, key, unit, points)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}

fn export_chart(
    writer: impl std::io::Write,
    key: &str,
    unit: &str,
    points: &[db::Point],
) -> anyhow::Result<()> {
    let mut out = csv::Writer::from_writer(writer);
    out.write_record(["utc", "metric", "value", "unit", "source", "interval_s"])?;
    for s in points {
        out.serialize((s.ts, key, s.value, unit, Lang::En.source(s.source), s.step))?;
    }
    out.flush()?;
    Ok(())
}

impl App {
    pub(crate) fn clear_date(&mut self) {
        self.date.clear();
        if self.calendar_day.take().is_some() {
            self.query.span = DAY;
        }
    }

    fn show_day(&mut self, day: Option<NaiveDate>) {
        if let Some(day) = day
            && let Some((start, end)) = day_bounds(day)
        {
            self.query.end = end;
            self.query.span = end - start;
            self.calendar_day = Some(day);
            self.date = day.to_string();
        } else {
            self.error = self
                .edit
                .lang
                .t("Použijte formát RRRR-MM-DD.", "Use YYYY-MM-DD.")
                .into();
        }
    }

    fn history(&mut self, ui: &mut Ui) {
        let t = self.edit.lang;
        let old = self.query;
        let Some(m) = self.view.metric(old.metric) else {
            self.query.metric = 0;
            self.refresh();
            return;
        };
        let mut archived_end = None;
        let archived_label = |m: Metric| format!("{} · {}", m.name(t), t.t("archiv", "archived"));
        ui.horizontal_wrapped(|ui| {
            ui.heading(t.t("Historie", "History"));
            ComboBox::from_id_salt("metric")
                .width(235.)
                .selected_text(if old.metric >= METRICS.len() {
                    archived_label(m)
                } else {
                    m.name(t).to_owned()
                })
                .show_ui(ui, |ui| {
                    for (i, &item) in METRICS.iter().enumerate() {
                        if self.view.latest.contains_key(item.key) || i == old.metric {
                            ui.selectable_value(&mut self.query.metric, i, item.name(t));
                        }
                    }
                    for (i, item, last) in self.view.archived() {
                        let label = archived_label(item);
                        if ui
                            .selectable_value(&mut self.query.metric, i, label)
                            .changed()
                        {
                            archived_end = Some(last);
                        }
                    }
                });
            for (s, label) in [
                (3600, "1 h"),
                (21600, "6 h"),
                (DAY, "24 h"),
                (7 * DAY, "7 d"),
                (30 * DAY, "30 d"),
                (365 * DAY, t.t("Rok", "Year")),
                (0, t.t("Vše", "All")),
            ] {
                if ui
                    .selectable_value(&mut self.query.span, s, label)
                    .changed()
                {
                    self.calendar_day = None;
                    self.date.clear();
                }
            }
        });
        let at = now();
        if let Some(last) = archived_end {
            self.clear_date();
            self.query.end = if self.query.span > 0 && last < at - self.query.span {
                last
            } else {
                0
            };
        }
        let end = if self.query.end == 0 {
            at
        } else {
            self.query.end
        };
        ui.horizontal_wrapped(|ui| {
            let step = self.query.span;
            if ui
                .add_enabled(step > 0, Button::new(ic::CARET_LEFT))
                .clicked()
            {
                if let Some(day) = self.calendar_day {
                    self.show_day(day.pred_opt());
                } else {
                    self.query.end = end - step;
                }
            }
            if ui
                .add_enabled(step > 0 && end < at, Button::new(ic::CARET_RIGHT))
                .clicked()
            {
                if let Some(day) = self.calendar_day {
                    self.show_day(day.succ_opt());
                } else {
                    self.query.end = if end + step >= at { 0 } else { end + step };
                }
            }
            ui.add(
                TextEdit::singleline(&mut self.date)
                    .hint_text("YYYY-MM-DD")
                    .desired_width(133.),
            );
            if ui.button(t.t("Přejít na den", "Go to day")).clicked() {
                self.show_day(NaiveDate::parse_from_str(&self.date, "%Y-%m-%d").ok());
            }
            if ui.button(t.t("Nyní", "Now")).clicked() {
                self.query.end = 0;
                self.clear_date();
            }
            let start = if old.span == 0 {
                self.view.first
            } else {
                end - old.span
            };
            ui.colored_label(
                muted(ui),
                format!(
                    "{}  —  {}",
                    format_time(start, "%d.%m.%Y %H:%M"),
                    format_time(end, "%d.%m.%Y %H:%M")
                ),
            );
        });
        if old != self.query {
            self.refresh();
        }
        if self.view.query != self.query {
            ui.spinner();
            return;
        }
        let Some(m) = self.view.metric(self.query.metric) else {
            return;
        };
        let data = &self.view.chart;
        let Some((lo, hi)) = extremes(&data.points) else {
            ui.label(t.t(
                "Ve zvoleném období nejsou data.",
                "No data for this interval.",
            ));
            return;
        };
        let start = if old.span == 0 {
            self.view.first
        } else {
            end - old.span
        };
        panel(ui).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                title(ui, weather_icon(m), m.name(t));
                if lo == hi {
                    ui.label(reading_value(m, t, lo));
                } else {
                    ui.label(format!("   Min  {}     Max  {}", reading_value(m, t, lo), reading_value(m, t, hi)));
                }
            });
            let id = ("history", old.metric, old.span, old.end);
            let plot = Plot::new(id)
                .height((ui.ctx().content_rect().height() - 335.).clamp(240., 650.))
                .grid_spacing(32.0..=110.0)
                .grid_fade(0.35)
                .show_background(false)
                .include_x(start as f64)
                .include_x(end as f64)
                .allow_zoom([true, false])
                .allow_drag([true, false])
                .allow_scroll(false)
                .x_axis_formatter(move |mark, range| format_time(mark.value as i64, if range.end() - range.start() > 172800. { "%d.%m." } else { "%H:%M" }))
                .label_formatter(move |pos| match pos {
                    HoverPosition::NearDataPoint { position, .. } => Some(format!("{}\n{}", format_time(position.x as i64, "%d.%m.%Y %H:%M:%S %Z"), reading_value(m, t, position.y))),
                    _ => None,
                });
            // Give single readings and flat traces a scale independent of the time span.
            let plot = if m.unit == "0/1" {
                plot.include_y(0.).include_y(1.)
                    .y_grid_spacer(|_| vec![GridMark { value: 0., step_size: 1. }, GridMark { value: 1., step_size: 1. }])
                    .y_axis_formatter(move |mark, _| reading_value(m, t, mark.value))
            } else if lo == hi {
                let bottom = if m.unit == "°C" { lo - 1. } else { (lo - 1.).max(0.) };
                plot.include_y(bottom).include_y(hi + 1.)
            } else {
                plot
            };
            let color = metric_color(ui, m);
            plot.show(ui, |plot| {
                for (id, group) in data.segments().enumerate() {
                    let pts = group.iter().map(|p| [p.ts as f64, p.value]).collect::<Vec<_>>();
                    if pts.len() == 1 || m.unit == "°" {
                        plot.points(Points::new(m.name(t), pts).radius(2.5).color(color).id(Id::unique(("trace", id))));
                    } else {
                        plot.line(Line::new(m.name(t), pts).color(color).width(2.).id(Id::unique(("trace", id))));
                    }
                }
            });
            ui.colored_label(
                muted(ui),
                t.t("Přiblížení pomocí Ctrl + kolečko, tažením posunete čas. Dvojklik obnoví rozsah.", "Ctrl + scroll to zoom, drag to move through time. Double-click to reset."),
            );
        });
        if ui
            .add_enabled(
                !self.storage.busy(),
                Button::new(t.t("Exportovat graf do CSV", "Export chart to CSV")),
            )
            .clicked()
            && let Some(path) = rfd::FileDialog::new()
                .add_filter("CSV", &["csv", "CSV"])
                .set_file_name("rosnicka.csv")
                .save_file()
        {
            let copy = data.points.clone();
            let key = m.key.to_owned();
            let unit = m.unit.to_owned();
            self.run_job(move |_| {
                save_chart(&path, &key, &unit, &copy)?;
                Ok(Event::BackedUp)
            });
        }
    }

    fn sources(&self, ui: &mut Ui) {
        let t = self.edit.lang;
        if let Some(port) = self.port {
            ui.label(format!(
                "{}   ·   TCP {port}   ·   /data/report/",
                t.t("Přijímám ze sítě", "Listening on LAN")
            ));
        } else if !self.listen_error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.listen_error);
        } else {
            ui.label(t.t("Místní příjem je vypnutý.", "Local receiver is off."));
        }
        let at = self.last_packet.max(self.view.last_local);
        if at > 0 {
            ui.label(format!(
                "{}   {}",
                t.t("Poslední místní měření", "Last local reading"),
                format_time(at, "%d. %m. %Y   %H:%M:%S")
            ));
        }
        if let Some((i, n, k)) = self.progress {
            ui.add(
                ProgressBar::new(if n == 0 { 1. } else { i as f32 / n as f32 })
                    .text(format!("Ecowitt   {i}/{n}    ·    +{k}")),
            );
        }
        if !self.sync_error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.sync_error);
        }
    }
    fn database_controls(&mut self, ui: &mut Ui) {
        let t = self.edit.lang;
        let enabled = self.can_restart() && !self.preview && !self.updater.installing();
        let choose = t.t("Vybrat složku…", "Choose folder…");
        ui.label(t.t(
            "Rosnička otevře soubor rosnicka.data včetně nastavení. Pokud chybí, vytvoří prázdnou databázi s výchozím nastavením.",
            "Rosnička opens rosnicka.data with its saved settings. If the file is missing, it creates an empty database with default settings.",
        ));
        if ui.add_enabled(enabled, Button::new(choose)).clicked()
            && let Some(folder) = rfd::FileDialog::new()
                .set_title(choose)
                .set_directory(self.bus.path.parent().unwrap_or(&self.storage.root))
                .pick_folder()
        {
            self.switch_database(folder);
        }
        if !enabled && !self.preview {
            ui.label(t.t(
                "Nejprve uložte nebo vraťte změny a dokončete práci s databází.",
                "Save or revert your edits and finish database work first.",
            ));
        }
        if self.storage.switching() {
            ui.disable();
        }
    }

    fn database(&mut self, ui: &mut Ui) {
        let t = self.edit.lang;

        panel(ui).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            title(ui, ic::DATABASE, t.t("Místní databáze", "Local database"));
            ui.label(self.bus.path.display().to_string());
            self.database_controls(ui);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        !self.storage.busy(),
                        Button::new(t.t("Zálohovat…", "Back up…")),
                    )
                    .clicked()
                    && let Some(folder) = rfd::FileDialog::new()
                        .set_title(t.t(
                            "Vyberte složku pro zálohu bez souboru rosnicka.data",
                            "Choose a backup folder without rosnicka.data",
                        ))
                        .pick_folder()
                {
                    self.run_job(move |path| {
                        crate::storage::backup(path, &folder, t)?;
                        Ok(Event::BackedUp)
                    });
                }
                if ui
                    .add_enabled(
                        !self.storage.busy(),
                        Button::new(t.t("Zredukovat starší data…", "Compact older readings…")),
                    )
                    .clicked()
                {
                    self.cleanup = db::latest_day(now()).ok().map(|d| d.to_string());
                }
            });
            self.cleanup_controls(ui);
        });
        self.database_health(ui);
        panel(ui).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            title(
                ui,
                ic::ARROWS_CLOCKWISE,
                t.t("Příjem a obnova dat", "Collection and recovery"),
            );
            self.sources(ui);
            if let Some(sync) = &self.sync {
                ui.horizontal(|ui| {
                    if ui.button(t.t("Doplnit mezery", "Fill gaps")).clicked() {
                        sync.request(false);
                    }
                    if ui
                        .button(t.t("Znovu prověřit mezery", "Retry unresolved gaps"))
                        .clicked()
                    {
                        sync.request(true);
                    }
                });
            } else if ui.link(t.t("Nastavit zdroje", "Set up sources")).clicked() {
                self.page = Page::Settings;
            }
        });
        panel(ui).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            title(ui, ic::HARD_DRIVE, t.t("Import z karty SD", "SD card import"));
            ui.label(t.t(
                "Místní časy v CSV se načítají v pásmu Europe/Prague. Rosnička použije skutečné časy měření.",
                "Local CSV times use Europe/Prague. Rosnička uses the original observation times.",
            ));
            ui.horizontal(|ui| {
                if ui.add_enabled(!self.storage.busy(), Button::new(t.t("Vybrat soubory CSV…", "Select CSV files…"))).clicked()
                    && let Some(paths) = rfd::FileDialog::new().add_filter("CSV", &["csv", "CSV"]).pick_files()
                {

                    self.pending = None;
                    self.run_job(move |_| Ok(Event::Preview(sd::read(&paths)?)));
                }
                if self.storage.busy() {
                    ui.spinner();
                }
            });
            if let Some(p) = &self.pending {
                ui.label(format!("{}  {}     ·     {}  {}", t.t("Hodnoty", "Values"), p.data.len(), t.t("Vynechané řádky", "Skipped rows"), p.skipped));
                if let (Some(a), Some(b)) = (p.data.first(), p.data.last()) {
                    ui.label(format!("{}  —  {}", format_time(a.ts, "%d.%m.%Y %H:%M"), format_time(b.ts, "%d.%m.%Y %H:%M")));
                }
                if !p.unknown.is_empty() {
                    ui.label(format!("{}  {}", t.t("Nepoužité sloupce", "Ignored columns"), p.unknown.join(", ")));
                }
                let enabled = !p.data.is_empty() && !self.storage.busy();
                ui.horizontal(|ui| {
                    if ui.add_enabled(enabled, Button::new(t.t("Potvrdit import", "Confirm import"))).clicked() {
                        let data = self.pending.take().unwrap().data;

                        self.run_job(move |path| Ok(Event::Imported(db::insert(&mut db::open(path)?, &data)?)));
                    }
                    if ui.button(t.t("Zrušit", "Cancel")).clicked() {
                        self.pending = None;
                    }
                });
            }
        });
    }
}
impl App {
    fn settings(&mut self, ui: &mut Ui) {
        let t = self.edit.lang;
        ui.horizontal(|ui| {
            ui.heading(t.t("Nastavení", "Settings"));
            ui.selectable_value(&mut self.page, Page::Settings, t.t("Obecné", "General"));
            ui.selectable_value(&mut self.page, Page::Database, t.t("Databáze", "Database"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if primary(ui, t.t("Uložit a použít", "Save and apply")).clicked() {
                    self.error.clear();
                    if let Err(e) = self.save() {
                        self.error = e.to_string();
                    }
                }
                if ui.button(t.t("Vrátit změny", "Revert")).clicked() {
                    self.edit = self.cfg.clone();
                    ui.ctx().set_theme(self.edit.theme);
                    if !self.preview {
                        self.keys = crate::cloud::Keys::load();
                        self.keys_changed = false;
                    }
                }
            });
        });
        if self.preview {
            ui.label(t.t(
                "Ukázka nepoužívá síť, systémové nastavení ani skutečnou databázi.",
                "Preview uses no network, system preferences or real database.",
            ));
        }
        if self.page == Page::Database {
            self.database(ui);
            return;
        }
        ui.columns(2, |cols| {
            let ui = &mut cols[0];
            panel(ui).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                title(ui, ic::GEAR_SIX, t.t("Aplikace", "Application"));
                ui.horizontal(|ui| {
                    ui.label(t.t("Jazyk", "Language"));
                    ui.selectable_value(&mut self.edit.lang, Lang::Cs, "Čeština");
                    ui.selectable_value(&mut self.edit.lang, Lang::En, "English");
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(t.t("Vzhled", "Theme"));
                    for (theme, name) in [
                        (Appearance::System, t.t("Systém", "System")),
                        (Appearance::Dark, t.t("Tmavý", "Dark")),
                        (Appearance::Light, t.t("Světlý", "Light")),
                    ] {
                        if ui.selectable_value(&mut self.edit.theme, theme, name).changed() {
                            ui.ctx().set_theme(theme);
                        }
                    }
                });
                ui.add_enabled_ui(cfg!(windows) && !self.preview, |ui| {
                    ui.checkbox(&mut self.edit.tray, t.t("Při zavření skrýt do oznamovací oblasti", "Close to tray"));
                    ui.checkbox(&mut self.edit.startup, t.t("Spustit po přihlášení do Windows", "Start at Windows sign-in"));
                });
            });
            panel(ui).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                title(ui, ic::BROADCAST, t.t("Místní síť", "Local network"));
                ui.add_enabled(!self.preview, Checkbox::new(&mut self.edit.listen, t.t("Přijímat data ze stanice", "Receive station uploads")));
                ui.horizontal(|ui| {
                    ui.label("Port");
                    ui.add(DragValue::new(&mut self.edit.port).range(1..=65535));
                });
                ui.label(t.t("Povolená IPv4 stanice (nepovinné)", "Allowed station IPv4 (optional)"));
                ui.text_edit_singleline(&mut self.edit.ip);
                ui.colored_label(
                    muted(ui),
                    t.t(
                        "V konzoli zvolte Vlastní server › Ecowitt. Zadejte místní IP tohoto PC, uvedený port a cestu /data/report/. Povolte pouze v důvěryhodné síti.",
                        "Choose Customized › Ecowitt on the console. Use this PC’s LAN IP, the port above and /data/report/. Enable on trusted networks only.",
                    ),
                );
            });
            let ui = &mut cols[1];
            panel(ui).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                title(ui, ic::CLOUD, "Ecowitt");
                ui.add_enabled(!self.preview, Checkbox::new(&mut self.edit.cloud, t.t("Automaticky doplňovat historii", "Recover missing history automatically")));
                ui.label(t.t("MAC adresa stanice", "Station MAC address"));
                ui.add(TextEdit::singleline(&mut self.edit.mac).hint_text("AA:BB:CC:DD:EE:FF"));
                ui.label("Application Key");
                self.keys_changed |= ui.add(TextEdit::singleline(&mut self.keys.app).password(true)).changed();
                ui.label("API Key");
                self.keys_changed |= ui.add(TextEdit::singleline(&mut self.keys.api).password(true)).changed();
                ui.horizontal(|ui| {
                    ui.label(t.t("Obnovit posledních", "Recover last"));
                    ui.add(DragValue::new(&mut self.edit.days).range(1..=crate::cloud::HORIZON));
                    ui.label(t.t("dní", "days"));
                });
                ui.colored_label(
                    muted(ui),
                    t.t(
                        "Oba klíče najdete v Ecowitt › Private Center. Historie starší 90 dnů má nižší rozlišení.",
                        "Both keys are in Ecowitt › Private Center. History older than 90 days has lower resolution.",
                    ),
                );
                ui.colored_label(
                    muted(ui),
                    if cfg!(windows) {
                        t.t("Klíče ukládá Správce pověření Windows.", "Keys are stored in Windows Credential Manager.")
                    } else {
                        t.t("Vývojový režim uchovává klíče pouze v paměti.", "Development builds keep keys in memory only.")
                    },
                );
            });
            panel(ui).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                title(ui, ic::ARROWS_CLOCKWISE, t.t("Aktualizace", "Updates"));
                self.update_controls(ui);
            });
            panel(ui).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                title(ui, ic::PULSE, t.t("Stav připojení", "Connections"));
                self.sources(ui);
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prague_calendar_days_follow_both_clock_changes() {
        for (date, hours) in [
            ("2025-01-02", 24),
            ("2025-03-30", 23),
            ("2025-07-02", 24),
            ("2025-10-26", 25),
        ] {
            let day = date.parse::<NaiveDate>().unwrap();
            let (start, end) = day_bounds(day).unwrap();
            assert_eq!(end - start + 1, hours * 3600);
            assert_eq!(format_time(start, "%F %T"), format!("{date} 00:00:00"));
            assert_eq!(format_time(end, "%F %T"), format!("{date} 23:59:59"));
            assert_eq!(day_bounds(day.succ_opt().unwrap()).unwrap().0, end + 1);
        }
        let autumn = day_bounds("2025-10-26".parse().unwrap()).unwrap().0;
        assert_eq!(format_time(autumn + 7200, "%R %Z"), "02:00 CEST");
        assert_eq!(format_time(autumn + 10800, "%R %Z"), "02:00 CET");
    }

    #[test]
    fn only_system_theme_tracks_os_changes() {
        let ctx = Context::default();
        setup(&ctx, Appearance::System);
        let render = |system_theme| {
            let input = RawInput {
                system_theme,
                ..Default::default()
            };
            ctx.run_ui(input, |_| {}).textures_delta.clear();
            ctx.theme()
        };
        assert_eq!(render(None), Theme::Light);
        assert_eq!(render(Some(Theme::Dark)), Theme::Dark);
        assert_eq!(render(Some(Theme::Light)), Theme::Light);
        ctx.set_theme(Appearance::Dark);
        assert_eq!(render(Some(Theme::Light)), Theme::Dark);
        ctx.set_theme(Appearance::Light);
        assert_eq!(render(Some(Theme::Dark)), Theme::Light);
        ctx.set_theme(Appearance::System);
        assert_eq!(render(Some(Theme::Dark)), Theme::Dark);
    }

    #[test]
    fn exporting_a_chart_never_truncates_an_archive_or_log() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        for name in [
            "rosnicka.data",
            "rosnicka.data-wal",
            "rosnicka.data-shm",
            "database.json",
        ] {
            let path = dir.path().join(name);
            std::fs::write(&path, b"unchanged")?;
            assert!(save_chart(&path, "tempf", "°C", &[]).is_err());
            assert_eq!(std::fs::read(&path)?, b"unchanged");
        }
        let csv = dir.path().join("chart.csv");
        std::fs::hard_link(dir.path().join("rosnicka.data"), &csv)?;
        save_chart(&csv, "tempf", "°C", &[])?;
        assert_eq!(
            std::fs::read(dir.path().join("rosnicka.data"))?,
            b"unchanged"
        );
        assert!(std::fs::read_to_string(csv)?.starts_with("utc,"));
        Ok(())
    }

    #[test]
    fn archived_charts_export_the_original_key_unit_and_source() -> anyhow::Result<()> {
        let mut bytes = vec![];
        let point = db::Point {
            ts: 600,
            source: SD,
            step: 60,
            value: -7.25,
        };
        export_chart(&mut bytes, "test_temperature", "°C", &[point])?;
        assert_eq!(
            String::from_utf8(bytes)?,
            "utc,metric,value,unit,source,interval_s\n600,test_temperature,-7.25,°C,SD,60\n"
        );
        Ok(())
    }

    #[test]
    fn overview_lists_each_metric_once() {
        let mut keys: Vec<_> = overview_groups(Lang::Cs)
            .iter()
            .flat_map(|group| group.keys.iter().copied())
            .collect();
        for (_, outside, inside) in climate_rows(Lang::Cs) {
            keys.push(outside);
            keys.extend(inside);
        }
        let mut expected: Vec<_> = METRICS.iter().map(|m| m.key).collect();
        keys.sort_unstable();
        expected.sort_unstable();
        assert_eq!(keys, expected);
    }
}
