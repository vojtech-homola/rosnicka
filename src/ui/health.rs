use super::*;
use crate::cloud::{self, Report};

#[derive(Default)]
pub(crate) struct Health {
    report: Option<Report>,
    error: Option<String>,
    loading: bool,
    refresh_at: i64,
    sd_only: bool,
}

impl Health {
    pub fn invalidate(&mut self) {
        self.refresh_at = 0;
    }
    pub fn finish(&mut self, result: anyhow::Result<Report>) {
        self.loading = false;
        if self.refresh_at != 0 {
            self.refresh_at = now() + 300;
        }
        match result {
            Ok(report) => {
                self.report = Some(report);
                self.error = None;
            }
            Err(e) => self.error = Some(e.to_string()),
        }
    }
}

fn duration_text(seconds: i64) -> String {
    let mins = (seconds + 30) / 60;
    if mins >= 1440 {
        format!(
            "{} d  {} h  {} min",
            mins / 1440,
            mins % 1440 / 60,
            mins % 60
        )
    } else if mins >= 60 {
        format!("{} h  {} min", mins / 60, mins % 60)
    } else {
        format!("{mins} min")
    }
}

impl App {
    pub(super) fn cleanup_controls(&mut self, ui: &mut Ui) {
        let t = self.edit.lang;
        let Some(mut text) = self.cleanup.take() else {
            return;
        };
        let latest = db::latest_day(now()).ok();
        let mut close = false;
        ui.label(t.t(
            "Zůstane poslední měření a nejvyšší náraz větru za každých pět minut. Další měření zůstanou tam, kde by vznikla mezera delší než 5 min 30 s. Změnu nelze vrátit. Nejprve vytvořte zálohu.",
            "Keep the last reading and peak gust per five minutes, plus any readings needed to avoid gaps over 5 min 30 s. This is permanent. Back up first.",
        ));
        ui.horizontal_wrapped(|ui| {
            ui.label(t.t("Do data včetně", "Through date"));
            ui.add(
                TextEdit::singleline(&mut text)
                    .hint_text("YYYY-MM-DD")
                    .desired_width(120.),
            );
            if let Some(latest) = latest {
                ui.colored_label(
                    muted(ui),
                    format!("{}  {latest}", t.t("Nejpozději", "Latest allowed")),
                );
            }
            let date = text
                .parse::<NaiveDate>()
                .ok()
                .filter(|d| latest.is_some_and(|last| *d <= last));
            if ui
                .add_enabled(
                    !self.storage.busy() && date.is_some(),
                    Button::new(t.t("Potvrdit redukci", "Confirm compaction")),
                )
                .clicked()
                && let Some(day) = date
            {
                close = true;

                self.run_job(move |path| {
                    Ok(Event::Compacted(db::compact(
                        &mut db::open(path)?,
                        now(),
                        day,
                    )?))
                });
            }
            close |= ui.button(t.t("Zrušit", "Cancel")).clicked();
        });
        if !close {
            self.cleanup = Some(text);
        }
    }

    pub(super) fn database_health(&mut self, ui: &mut Ui) {
        let t = self.edit.lang;
        let health = &mut self.health;
        if !health.loading && now() >= health.refresh_at {
            health.loading = true;
            health.refresh_at = now() + 300;
            let mac = self.cfg.mac.clone();
            let days = self.cfg.days;
            self.bus.task(move |path| {
                Ok(Event::Health(db::open(path).and_then(|db| {
                    cloud::assess(&db, &mac, now(), days, false)
                })))
            });
        }

        panel(ui).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                title(ui, ic::PULSE, t.t("Úplnost dat", "Database health"));
                if health.loading {
                    ui.spinner();
                } else if ui.button(t.t("Přepočítat", "Refresh")).clicked() {
                    health.invalidate();
                }
            });
            if let Some(e) = &health.error {
                ui.colored_label(ui.visuals().error_fg_color, e);
                return;
            }
            if let Some(report) = &health.report {
                render_report(ui, t, report, self.cfg.cloud, &mut health.sd_only);
            }
        });
    }
}

fn stamp(ts: Option<i64>) -> String {
    ts.map(|s| format_time(s, "%d.%m.%Y %H:%M"))
        .unwrap_or_else(|| "—".into())
}

fn render_report(ui: &mut Ui, t: Lang, report: &Report, cloud: bool, sd_only: &mut bool) {
    ui.horizontal_wrapped(|ui| {
        ui.label(t.t("První měření", "First reading"));
        ui.strong(stamp(report.first));
        ui.label(t.t("Poslední měření", "Last reading"));
        ui.strong(stamp(report.last));
        ui.label(t.t("Poslední doplnění z Ecowitt", "Last Ecowitt recovery"));
        ui.strong(stamp(report.recovered));
    });
    if report.first.is_none() {
        ui.label(t.t("Zatím žádná měření.", "No readings yet."));
        return;
    }
    ui.colored_label(muted(ui), t.t(
        "Kontrola posledních 730 dní vynechává posledních 15 minut. Mezera znamená více než 5 min 30 s mezi měřeními.",
        "Checks the last 730 days, allowing 15 minutes for uploads. Gaps exceed 5 min 30 s between readings.",
    ));
    if !report.silent.is_empty() {
        let names = report
            .silent
            .iter()
            .map(|&i| METRICS[i].name(t))
            .collect::<Vec<_>>()
            .join(", ");
        ui.colored_label(
            ui.visuals().warn_fg_color,
            format!(
                "{}  {names}",
                t.t(
                    "O více než den pozadu za ostatními měřeními",
                    "Over a day behind other readings"
                )
            ),
        );
    }
    if report.gaps.is_empty() {
        ui.colored_label(accent(ui), t.t("Bez zjištěných mezer", "No gaps detected"));
        return;
    }
    let total = report.gaps.iter().map(|g| g.end - g.start).sum::<i64>();
    let sd = report.sd_gaps.len();
    let label = format!(
        "{}  {}    ·    {}  {}    ·    {}  {sd}",
        t.t("Mezery", "Gaps"),
        report.gaps.len(),
        t.t("Celková doba", "Combined duration"),
        duration_text(total),
        t.t("Pouze SD", "SD only")
    );
    CollapsingHeader::new(label)
        .id_salt("gap-list")
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(sd_only, false, t.t("Vše", "All"));
                ui.selectable_value(sd_only, true, t.t("Pouze SD", "SD only"));
                let hint = if cloud {
                    t.t(
                        "Karta SD může doplnit i mezery čekající na Ecowitt.",
                        "An SD import can also fill gaps awaiting Ecowitt.",
                    )
                } else {
                    t.t("Obnova z Ecowitt je vypnutá.", "Ecowitt recovery is off.")
                };
                ui.colored_label(muted(ui), hint);
            });
            let gaps = if *sd_only {
                &report.sd_gaps
            } else {
                &report.gaps
            };
            ScrollArea::vertical()
                .id_salt("gaps")
                .max_height(190.)
                .show_rows(ui, 22., gaps.len(), |ui, range| {
                    for index in range {
                        let g = &gaps[gaps.len() - 1 - index];
                        ui.horizontal(|ui| {
                            ui.label(format!(
                                "{}  —  {}",
                                stamp(Some(g.start)),
                                stamp(Some(g.end))
                            ));
                            ui.strong(duration_text(g.end - g.start));
                            if g.recoverable && cloud {
                                ui.colored_label(accent(ui), "Ecowitt / SD");
                            } else if g.recoverable {
                                ui.colored_label(
                                    muted(ui),
                                    t.t("SD · Ecowitt vypnut", "SD · Ecowitt off"),
                                );
                            } else {
                                ui.colored_label(ui.visuals().warn_fg_color, "SD");
                            }
                            let names = g
                                .metrics
                                .iter()
                                .map(|&i| METRICS[i].name(t))
                                .collect::<Vec<_>>()
                                .join(", ");
                            ui.add(Label::new(&names).truncate()).on_hover_text(names);
                        });
                    }
                });
        });
}
