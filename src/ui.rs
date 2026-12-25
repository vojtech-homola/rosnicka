use crate::{
    App, Page,
    db::{self, DAY},
    sd,
    weather::*,
    worker::Event,
};
use chrono::{DateTime, NaiveDate, TimeZone};
use eframe::egui::{Color32 as C, *};
use egui_phosphor::regular as ic;
use egui_plot::{HoverPosition, Line, Plot, Points};

const INK: C = C::from_rgb(19, 48, 53);
const TEAL: C = C::from_rgb(6, 123, 110);
const MINT: C = C::from_rgb(144, 236, 190);
const WHITE: C = C::WHITE;

pub fn setup(ctx: &Context, dark: bool) {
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
    ctx.set_theme(if dark { Theme::Dark } else { Theme::Light });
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
fn label(p: &Painter, pos: Pos2, text: impl ToString, size: f32, color: C) {
    p.text(
        pos,
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(size),
        color,
    );
}
fn spark(ui: &Ui, r: Rect, points: &[Sample], color: C) {
    if points.len() < 2 {
        return;
    }
    let low = points.iter().map(|p| p.value).fold(f64::INFINITY, f64::min);
    let high = points
        .iter()
        .map(|p| p.value)
        .fold(f64::NEG_INFINITY, f64::max);
    let at = now();
    let xy = |p: &Sample| {
        pos2(
            r.right() - r.width() * (at - p.ts) as f32 / DAY as f32,
            if low == high {
                r.center().y
            } else {
                r.bottom() - r.height() * ((p.value - low) / (high - low)) as f32
            },
        )
    };
    let painter = ui.painter_at(r.expand(2.));
    for part in points.chunk_by(|a, b| b.ts - a.ts <= a.step.max(b.step).max(60) * 2) {
        if part.len() < 2 {
            continue;
        }
        let mut mesh = Mesh::default();
        for (i, p) in part.iter().enumerate() {
            let v = xy(p);
            mesh.colored_vertex(v, color.gamma_multiply(0.24));
            mesh.colored_vertex(pos2(v.x, r.bottom()), color.gamma_multiply(0.01));
            let j = i as u32 * 2;
            if j > 0 {
                mesh.add_triangle(j - 2, j - 1, j);
                mesh.add_triangle(j - 1, j, j + 1);
            }
        }
        painter.add(mesh);
        painter.add(Shape::line(
            part.iter().map(xy).collect(),
            Stroke::new(1.7, color),
        ));
    }
}

fn compass(p: &Painter, c: Pos2, l: Lang, bearing: Option<f64>) {
    for i in 0..48 {
        let v = Vec2::angled(i as f32 * std::f32::consts::TAU / 48.);
        p.line_segment(
            [c + v * if i % 3 == 0 { 49. } else { 53. }, c + v * 56.],
            Stroke::new(1.2, MINT.gamma_multiply(0.6)),
        );
    }
    for (n, v) in [
        (l.t("S", "N"), -Vec2::Y),
        (l.t("J", "S"), Vec2::Y),
        (l.t("V", "E"), Vec2::X),
        (l.t("Z", "W"), -Vec2::X),
    ] {
        p.text(
            c + v * 68.,
            Align2::CENTER_CENTER,
            n,
            FontId::proportional(13.),
            MINT,
        );
    }
    if let Some(b) = bearing {
        let d = Vec2::angled((b as f32 - 90.).to_radians());
        let w = d.rot90() * 8.;
        p.add(Shape::convex_polygon(
            vec![c + w, c + d * 45., c - w, c - d * 20.],
            MINT,
            Stroke::NONE,
        ));
        p.circle_filled(c, 4., INK);
    }
}
fn source_color(ui: &Ui, src: i64) -> C {
    match src {
        LAN => accent(ui),
        SD => C::from_rgb(52, 142, 219),
        _ => C::from_rgb(154, 116, 209),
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
fn format_time(t: i64, tz: chrono_tz::Tz, fmt: &str) -> String {
    DateTime::from_timestamp(t, 0)
        .map(|d| d.with_timezone(&tz).format(fmt).to_string())
        .unwrap_or_default()
}

impl App {
    fn tz(&self) -> chrono_tz::Tz {
        self.cfg.zone.parse().unwrap_or(chrono_tz::Europe::Prague)
    }
    fn reading(&self, key: &str) -> String {
        let m = METRICS.iter().find(|m| m.key == key).unwrap();
        self.view
            .latest
            .get(key)
            .map(|s| m.format(self.edit.lang, s.value))
            .unwrap_or_else(|| "—".into())
    }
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
                            ui.label(RichText::new("Rosnička").size(23.).strong());
                            ui.add_space(if ui.available_width() > 780. { 32. } else { 0. });
                            for (page, icon, name) in [
                                (Page::Overview, ic::CLOUD_SUN, t.t("Přehled", "Overview")),
                                (Page::History, ic::CHART_LINE, t.t("Grafy", "History")),
                                (Page::Archive, ic::DATABASE, t.t("Archiv", "Archive")),
                                (Page::Settings, ic::GEAR_SIX, t.t("Nastavení", "Settings")),
                            ] {
                                if ui
                                    .add(
                                        Button::new(format!("{icon}  {name}"))
                                            .frame_when_inactive(self.page == page)
                                            .selected(self.page == page)
                                            .corner_radius(8),
                                    )
                                    .clicked()
                                {
                                    self.page = page;
                                }
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let age = now() - self.last_packet.max(self.view.last_local);
                                let (status, color) = if self.preview {
                                    (t.t("Ukázka", "Preview"), C::from_rgb(138, 113, 205))
                                } else if self.port.is_some() && age <= 120 {
                                    (t.t("Živě", "Live"), accent(ui))
                                } else if self.cfg.listen {
                                    (t.t("Bez signálu", "No signal"), C::from_rgb(198, 117, 43))
                                } else {
                                    (t.t("Místní příjem vypnut", "LAN off"), muted(ui))
                                };
                                ui.label(
                                    RichText::new(format!("{} {status}", ic::DOT))
                                        .size(13.)
                                        .color(color),
                                );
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
                                match self.page {
                                    Page::Overview => self.overview(ui),
                                    Page::History => self.history(ui),
                                    Page::Archive => self.archive(ui),
                                    Page::Settings => self.settings(ui),
                                }
                            });
                    });
            });
    }
    fn choose(&mut self, index: usize) {
        self.query.metric = index;
        self.query.end = 0;
        self.date.clear();
        self.page = Page::History;
        self.refresh();
    }
    fn overview(&mut self, ui: &mut Ui) {
        let t = self.edit.lang;
        let empty = self.view.latest.is_empty();
        let latest = self.view.latest.values().max_by_key(|s| s.ts);
        ui.horizontal(|ui| {
            ui.heading(t.t("Počasí u vás", "Your weather"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(p) = latest {
                    ui.colored_label(
                        muted(ui),
                        format!(
                            "{}    ·    {}",
                            t.source(p.source),
                            format_time(p.ts, self.tz(), "%d. %m. %Y    %H:%M:%S")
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
            self.welcome(ui);
            return;
        }
        let (r, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), 186.), Sense::click());
        let p = ui.painter_at(r);
        p.rect_filled(r, 18, INK);
        let x = r.left() + 24.;
        let y = r.top();
        let split = r.right() - r.width().min(1040.) * 0.36;
        label(
            &p,
            pos2(x, y + 30.),
            format!("{}   {}", ic::THERMOMETER, t.t("Venku", "Outdoors")),
            17.,
            MINT,
        );
        label(
            &p,
            pos2(x, y + 88.),
            format!("{} °C", self.reading("tempf")),
            51.,
            WHITE,
        );
        label(
            &p,
            pos2(x, y + 149.),
            format!(
                "{}   {} %",
                t.t("Vlhkost", "Humidity"),
                self.reading("humidity")
            ),
            16.,
            WHITE,
        );
        let chart = Rect::from_min_max(pos2(x + 176., y + 56.), pos2(split - 32., y + 133.));
        if let Some(data) = self.view.recent.get("tempf") {
            spark(ui, chart, data, MINT);
            if let Some((a, b)) = extremes(data) {
                label(
                    &p,
                    pos2(chart.left(), y + 29.),
                    format!(
                        "{} {}°    {} {}°",
                        ic::ARROW_DOWN,
                        t.number(a, 1),
                        ic::ARROW_UP,
                        t.number(b, 1)
                    ),
                    15.,
                    MINT,
                );
            }
        }
        label(
            &p,
            pos2(chart.left(), y + 156.),
            t.t("Posledních 24 hodin", "Last 24 hours"),
            13.,
            C::LIGHT_GRAY,
        );
        p.vline(
            split,
            y + 22. ..=y + 164.,
            Stroke::new(1., C::from_rgb(56, 88, 91)),
        );
        label(
            &p,
            pos2(split + 20., y + 30.),
            format!("{}   {}", ic::WIND, t.t("Vítr", "Wind")),
            17.,
            MINT,
        );
        label(
            &p,
            pos2(split + 20., y + 78.),
            self.reading("windspeedmph"),
            34.,
            WHITE,
        );
        label(&p, pos2(split + 20., y + 111.), "km/h", 15., WHITE);
        label(
            &p,
            pos2(split + 20., y + 149.),
            format!("{}°", self.reading("winddir")),
            17.,
            MINT,
        );
        compass(
            &p,
            pos2(r.right() - 97., y + 93.),
            t,
            self.view.latest.get("winddir").map(|p| p.value),
        );
        if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            self.choose(
                if ui
                    .input(|i| i.pointer.latest_pos())
                    .is_some_and(|p| p.x > split)
                {
                    2
                } else {
                    0
                },
            );
        }
        ui.add_space(4.);
        title(ui, ic::PULSE, t.t("Naměřené hodnoty", "Measurements"));
        let cols = (ui.available_width() / 230.).floor().clamp(3., 5.) as usize;
        let items: Vec<_> = METRICS
            .iter()
            .enumerate()
            .filter(|(_, m)| self.view.latest.contains_key(m.key))
            .collect();
        let width = (ui.available_width() - 10. * (cols - 1) as f32) / cols as f32;
        for row in items.chunks(cols) {
            ui.horizontal(|ui| {
                for &(index, &m) in row {
                    let s = self.view.latest[&m.key];
                    let (r, resp) = ui.allocate_exact_size(vec2(width, 120.), Sense::click());
                    let p = ui.painter();
                    let color = match m.unit {
                        "mm" | "mm/h" | "%" => C::from_rgb(52, 132, 205),
                        "W/m²" | "" => C::from_rgb(211, 137, 26),
                        "hPa" => C::from_rgb(150, 115, 209),
                        _ => accent(ui),
                    };
                    p.rect_filled(r, 13, ui.visuals().window_fill);
                    if resp.hovered() {
                        p.rect_stroke(r, 13, Stroke::new(1.4, color), StrokeKind::Inside);
                    }
                    label(p, r.min + vec2(14., 21.), weather_icon(m), 20., color);
                    label(p, r.min + vec2(41., 21.), m.name(t), 14., muted(ui));
                    let value = if m.unit == "0/1" {
                        if s.value == 0. {
                            t.t("Ne", "No").into()
                        } else {
                            t.t("Ano", "Yes").into()
                        }
                    } else {
                        format!("{} {}", m.format(t, s.value), m.unit)
                    };
                    label(
                        p,
                        r.min + vec2(15., 56.),
                        value,
                        26.,
                        ui.visuals().text_color(),
                    );
                    if let Some(samples) = self.view.recent.get(m.key) {
                        spark(
                            ui,
                            Rect::from_min_max(r.min + vec2(15., 83.), r.max - vec2(15., 12.)),
                            samples,
                            color,
                        );
                    }
                    p.circle_filled(
                        r.right_top() + vec2(-15., 21.),
                        3.,
                        source_color(ui, s.source),
                    );
                    let detail = format!(
                        "{} · {}\n{}",
                        t.source(s.source),
                        format_time(s.ts, self.tz(), "%d. %m. %Y %H:%M:%S"),
                        t.t("Otevřít graf", "Open chart")
                    );
                    if resp
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(detail)
                        .clicked()
                    {
                        self.choose(index);
                    }
                }
            });
        }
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
                Page::Archive,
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
fn extremes(s: &[Sample]) -> Option<(f64, f64)> {
    let first = s.first()?.value;
    Some(
        s.iter()
            .fold((first, first), |(a, b), s| (a.min(s.value), b.max(s.value))),
    )
}
impl App {
    fn history(&mut self, ui: &mut Ui) {
        let t = self.edit.lang;
        let old = self.query;
        let tz = self.tz();
        let m = METRICS[old.metric];
        ui.horizontal_wrapped(|ui| {
            ui.heading(t.t("Historie", "History"));
            ComboBox::from_id_salt("metric")
                .width(235.)
                .selected_text(m.name(t))
                .show_ui(ui, |ui| {
                    for (i, &item) in METRICS.iter().enumerate() {
                        if self.view.latest.contains_key(item.key) || i == old.metric {
                            ui.selectable_value(&mut self.query.metric, i, item.name(t));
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
                ui.selectable_value(&mut self.query.span, s, label);
            }
        });
        let at = now();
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
                self.query.end = end - step;
            }
            if ui
                .add_enabled(step > 0 && end < at, Button::new(ic::CARET_RIGHT))
                .clicked()
            {
                self.query.end = if end + step >= at { 0 } else { end + step };
            }
            ui.add(
                TextEdit::singleline(&mut self.date)
                    .hint_text("YYYY-MM-DD")
                    .desired_width(133.),
            );
            if ui.button(t.t("Přejít na den", "Go to day")).clicked() {
                if let Some(d) = NaiveDate::parse_from_str(&self.date, "%Y-%m-%d")
                    .ok()
                    .and_then(|d| d.and_hms_opt(23, 59, 59))
                    .and_then(|d| tz.from_local_datetime(&d).single())
                {
                    self.query.end = d.timestamp();
                    self.query.span = DAY;
                } else {
                    self.error = t.t("Použijte formát RRRR-MM-DD.", "Use YYYY-MM-DD.").into();
                }
            }
            if ui.button(t.t("Nyní", "Now")).clicked() {
                self.query.end = 0;
                self.date.clear();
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
                    format_time(start, tz, "%d.%m.%Y %H:%M"),
                    format_time(end, tz, "%d.%m.%Y %H:%M")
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
        let data = &self.view.chart;
        let Some((lo, hi)) = extremes(data) else {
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
                ui.label(format!("   Min  {} {}     Max  {} {}", m.format(t, lo), m.unit, m.format(t, hi), m.unit));
                ui.add_space(12.);
                for src in [LAN, SD, CLOUD] {
                    ui.colored_label(source_color(ui, src), format!("{} {}", ic::DOT, t.source(src)));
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
                .x_axis_formatter(move |mark, range| format_time(mark.value as i64, tz, if range.end() - range.start() > 172800. { "%d.%m." } else { "%H:%M" }))
                .label_formatter(move |pos| match pos {
                    HoverPosition::NearDataPoint { plot_name, position, .. } => Some(format!("{}\n{} {}  ·  {}", format_time(position.x as i64, tz, "%d.%m.%Y %H:%M:%S"), m.format(t, position.y), m.unit, plot_name)),
                    _ => None,
                });
            let bucket = (end - start) / 1500;
            let colors = [LAN, SD, CLOUD].map(|s| source_color(ui, s));
            plot.show(ui, |plot| {
                for (id, group) in data.chunk_by(|a, b| a.source == b.source && a.step == b.step && b.ts - a.ts <= a.step.max(60).max(bucket) * 2).enumerate() {
                    let first = group[0];
                    let name = if first.step == 0 { t.source(first.source).to_owned() } else { format!("{}  {} min", t.source(first.source), first.step / 60) };
                    let pts = group.iter().map(|p| [p.ts as f64, p.value]).collect::<Vec<_>>();
                    let c = colors[first.source as usize];
                    if pts.len() == 1 || m.unit == "°" {
                        plot.points(Points::new(name, pts).radius(2.5).color(c).id(Id::unique(("trace", id))));
                    } else {
                        plot.line(Line::new(name, pts).color(c).width(2.).id(Id::unique(("trace", id))));
                    }
                }
            });
            ui.colored_label(
                muted(ui),
                t.t("Přiblížení pomocí Ctrl + kolečko, tažením posunete čas. Dvojklik obnoví rozsah.", "Ctrl + scroll to zoom, drag to move through time. Double-click to reset."),
            );
        });
        if ui
            .button(t.t("Exportovat graf do CSV", "Export chart to CSV"))
            .clicked()
            && let Some(path) = rfd::FileDialog::new()
                .set_file_name("rosnicka.csv")
                .save_file()
        {
            let copy = data.clone();
            self.bus.task(move |_| {
                let mut out = csv::Writer::from_path(path)?;
                out.write_record(["utc", "metric", "value", "unit", "source", "interval_s"])?;
                for s in copy {
                    out.serialize((
                        s.ts,
                        s.key,
                        s.value,
                        m.unit,
                        Lang::En.source(s.source),
                        s.step,
                    ))?;
                }
                out.flush()?;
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
                format_time(at, self.tz(), "%d. %m. %Y   %H:%M:%S")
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
    fn archive(&mut self, ui: &mut Ui) {
        let t = self.edit.lang;
        ui.heading(t.t("Archiv měření", "Weather archive"));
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
                        .button(t.t("Znovu načíst celé období", "Recheck full period"))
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
                "Zkontrolujte interval záznamu konzole. Časy bez časového pásma se převedou podle nastavení stanice.",
                "Check the console recording interval. Local timestamps use the station time zone.",
            ));
            ui.horizontal(|ui| {
                if ui.add_enabled(!self.busy, Button::new(t.t("Vybrat soubory CSV…", "Select CSV files…"))).clicked()
                    && let Some(paths) = rfd::FileDialog::new().add_filter("CSV", &["csv", "CSV"]).pick_files()
                {
                    self.busy = true;
                    self.pending = None;
                    let zone = self.tz();
                    let step = self.cfg.interval * 60;
                    self.bus.task(move |_| Ok(Event::Preview(sd::read(&paths, zone, step)?)));
                }
                ui.label(format!("{}    ·    {} min", self.cfg.zone, self.cfg.interval));
                if self.busy {
                    ui.spinner();
                }
            });
            if let Some(p) = &self.pending {
                ui.label(format!("{}  {}     ·     {}  {}", t.t("Hodnoty", "Values"), p.data.len(), t.t("Vynechané řádky", "Skipped rows"), p.skipped));
                if let (Some(a), Some(b)) = (p.data.first(), p.data.last()) {
                    ui.label(format!("{}  —  {}", format_time(a.ts, self.tz(), "%d.%m.%Y %H:%M"), format_time(b.ts, self.tz(), "%d.%m.%Y %H:%M")));
                }
                if !p.unknown.is_empty() {
                    ui.label(format!("{}  {}", t.t("Nepoužité sloupce", "Ignored columns"), p.unknown.join(", ")));
                }
                let enabled = !p.data.is_empty();
                ui.horizontal(|ui| {
                    if ui.add_enabled(enabled, Button::new(t.t("Potvrdit import", "Confirm import"))).clicked() {
                        let data = self.pending.take().unwrap().data;
                        self.busy = true;
                        self.bus.task(move |path| Ok(Event::Imported(db::insert(&mut db::open(path)?, &data)?)));
                    }
                    if ui.button(t.t("Zrušit", "Cancel")).clicked() {
                        self.pending = None;
                    }
                });
            }
        });
        panel(ui).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            title(ui, ic::DATABASE, t.t("Místní databáze", "Local database"));
            ui.label(self.bus.path.display().to_string());
            ui.horizontal(|ui| {
                if ui.add_enabled(!self.busy, Button::new(t.t("Zálohovat…", "Back up…"))).clicked()
                    && let Some(dst) = rfd::FileDialog::new().set_file_name("rosnicka-backup.sqlite3").save_file()
                {
                    self.busy = true;
                    self.bus.task(move |path| {
                        anyhow::ensure!(!dst.exists(), "{}", t.t("Zvolte nový soubor.", "Choose a new file."));
                        db::open(path)?.backup("main", dst, None::<fn(rusqlite::backup::Progress)>)?;
                        Ok(Event::BackedUp)
                    });
                }
                if ui.add_enabled(!self.busy, Button::new(t.t("Zredukovat starší data…", "Compact older readings…"))).clicked() {
                    self.confirm = true;
                }
            });
            if self.confirm {
                ui.label(t.t(
                    "U dat starších než 365 dní zůstane za každých 5 minut poslední hodnota a nejvyšší náraz větru. Operace je nevratná. Nejprve vytvořte zálohu.",
                    "For data older than 365 days keep the last sample and peak gust per 5 minutes. This is permanent. Back up first.",
                ));
                ui.horizontal(|ui| {
                    if ui.button(t.t("Potvrdit redukci", "Confirm compaction")).clicked() {
                        self.confirm = false;
                        self.busy = true;
                        self.bus.task(|path| Ok(Event::Compacted(db::compact(&mut db::open(path)?, now())?)));
                    }
                    if ui.button(t.t("Zrušit", "Cancel")).clicked() {
                        self.confirm = false;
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
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if primary(ui, t.t("Uložit a použít", "Save and apply")).clicked() {
                    self.error.clear();
                    if let Err(e) = self.save() {
                        self.error = e.to_string();
                    }
                }
                if ui.button(t.t("Vrátit změny", "Revert")).clicked() {
                    self.edit = self.cfg.clone();
                    if !self.preview {
                        self.keys = crate::cloud::Keys::load();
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
                ui.checkbox(&mut self.edit.dark, t.t("Tmavý vzhled", "Dark mode"));
                ui.ctx().set_theme(if self.edit.dark { Theme::Dark } else { Theme::Light });
                ui.add_enabled_ui(cfg!(windows) && !self.preview, |ui| {
                    ui.checkbox(&mut self.edit.tray, t.t("Při zavření skrýt do oznamovací oblasti", "Close to tray"));
                    ui.checkbox(&mut self.edit.startup, t.t("Spustit po přihlášení do Windows", "Start at Windows sign-in"));
                });
                ui.label(t.t("Časové pásmo stanice", "Station time zone"));
                ui.text_edit_singleline(&mut self.edit.zone);
                ui.horizontal(|ui| {
                    ui.label(t.t("Interval záznamu SD", "SD interval"));
                    ui.add(DragValue::new(&mut self.edit.interval).range(1..=240).suffix(" min"));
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
                ui.add(TextEdit::singleline(&mut self.keys.app).password(true));
                ui.label("API Key");
                ui.add(TextEdit::singleline(&mut self.keys.api).password(true));
                ui.horizontal(|ui| {
                    ui.label(t.t("Obnovit posledních", "Recover last"));
                    ui.add(DragValue::new(&mut self.edit.days).range(1..=1460));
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
                title(ui, ic::PULSE, t.t("Stav připojení", "Connections"));
                self.sources(ui);
            });
        });
    }
}
