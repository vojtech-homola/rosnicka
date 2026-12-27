use super::{CURRENT, Check, REPOSITORY, SUPPORTED, check, install};
use crate::{App, db::DAY, weather::now};
use anyhow::Result;
use eframe::egui;
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Checking,
    Checked(Check),
    Downloading {
        count: Arc<AtomicU64>,
        total: u64,
    },
    Downloaded {
        bytes: Vec<u8>,
        version: semver::Version,
    },
    Installing,
    Restart,
    Error(String),
}

#[derive(Default)]
pub struct Updater {
    state: State,
    task: Option<JoinHandle<Result<State>>>,
    running: Option<install::RunningApp>,
}

impl Updater {
    pub fn new(preview: bool) -> Self {
        Self {
            running: if preview {
                None
            } else {
                install::RunningApp::register()
            },
            ..Default::default()
        }
    }

    pub fn available(&self) -> bool {
        matches!(
            self.state,
            State::Checked(Check::Available(_)) | State::Downloaded { .. }
        )
    }

    pub fn installing(&self) -> bool {
        matches!(self.state, State::Installing | State::Restart)
    }
}

fn due(last: i64, current: i64) -> bool {
    last <= 0 || last > current || current - last >= DAY
}

impl App {
    pub fn can_restart(&self) -> bool {
        self.cfg == self.edit
            && !self.keys_changed
            && !self.storage.busy()
            && !self.storage.switching()
            && self.pending.is_none()
            && !self.progress.is_some_and(|(i, n, _)| i < n)
    }

    fn check_updates(&mut self) {
        self.updater.state = State::Checking;
        self.updater.task = Some(thread::spawn(|| check().map(State::Checked)));
        if self.cfg.check_for_updates {
            self.cfg.last_update_check = now();
            self.edit.last_update_check = self.cfg.last_update_check;
            // A background check must not replace a damaged settings record.
            if !self.cfg.recovered
                && let Err(e) = self.cfg.save(&self.bus.path)
            {
                self.error = e.to_string();
            }
        }
    }

    // The main loop keeps polling while hidden in the tray.
    pub fn poll_updates(&mut self, ctx: &egui::Context) -> bool {
        if self.preview || !SUPPORTED || self.storage.switching() {
            return false;
        }
        if let Some(task) = &self.updater.task {
            if !task.is_finished() {
                ctx.request_repaint_after(Duration::from_millis(150));
                return false;
            }
            self.updater.state = match self.updater.task.take().unwrap().join() {
                Ok(Ok(state)) => state,
                Ok(Err(err)) => State::Error(err.to_string()),
                Err(_) => State::Error(
                    self.edit
                        .lang
                        .t("Úloha byla přerušena.", "Task interrupted.")
                        .into(),
                ),
            };
        }
        if matches!(self.updater.state, State::Restart) {
            return true;
        }
        if self
            .updater
            .running
            .as_mut()
            .is_some_and(install::RunningApp::restart_requested)
        {
            return self.can_restart();
        }
        if self.cfg.check_for_updates
            && due(self.cfg.last_update_check, now())
            && !matches!(self.updater.state, State::Downloaded { .. })
        {
            self.check_updates();
        }
        false
    }

    pub fn update_controls(&mut self, ui: &mut egui::Ui) {
        let t = self.edit.lang;
        let enabled = SUPPORTED && !self.preview;
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("Rosnička {CURRENT}"));
            if ui
                .add_enabled(
                    enabled
                        && self.updater.task.is_none()
                        && !matches!(self.updater.state, State::Downloaded { .. }),
                    egui::Button::new(t.t("Vyhledat aktualizace", "Check for updates")),
                )
                .clicked()
            {
                self.check_updates();
            }
        });
        ui.add_enabled(
            enabled,
            egui::Checkbox::new(
                &mut self.edit.check_for_updates,
                t.t(
                    "Kontrolovat automaticky každých 24 hodin",
                    "Check automatically every 24 hours",
                ),
            ),
        );
        let can_restart = self.can_restart();
        match &self.updater.state {
            State::Idle | State::Restart => {}
            State::Checking => {
                ui.label(t.t("Hledám aktualizace…", "Checking for updates…"));
            }
            State::Checked(Check::Unpublished) => {
                ui.label(t.t("Zatím nevyšla žádná verze.", "No releases published yet."));
            }
            State::Checked(Check::Current) => {
                ui.label(t.t("Máte aktuální verzi.", "Rosnička is up to date."));
            }
            State::Error(err) => {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    format!(
                        "{} {err}",
                        t.t("Aktualizace se nezdařila.", "Update failed.")
                    ),
                );
            }
            State::Checked(Check::Available(update)) => {
                let version = &update.version;
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!(
                        "{} {version}",
                        t.t("Dostupná verze", "Available version")
                    ));
                    ui.hyperlink_to(
                        t.t("Co je nového", "Release notes"),
                        format!("{REPOSITORY}/releases/tag/{version}"),
                    );
                });
                if ui
                    .button(t.t("Stáhnout aktualizaci", "Download update"))
                    .clicked()
                    && let State::Checked(Check::Available(update)) =
                        std::mem::take(&mut self.updater.state)
                {
                    let count = Arc::new(AtomicU64::default());
                    self.updater.state = State::Downloading {
                        count: count.clone(),
                        total: update.archive.size,
                    };
                    self.updater.task = Some(thread::spawn(move || {
                        Ok(State::Downloaded {
                            bytes: update.download(&count)?,
                            version: update.version,
                        })
                    }));
                }
            }
            State::Downloading { count, total } => {
                let done = count.load(Ordering::Relaxed);
                if done >= *total {
                    ui.label(t.t("Připravuji aktualizaci…", "Preparing update…"));
                } else {
                    ui.label(format!(
                        "{} {} / {} MB",
                        t.t("Stahuji", "Downloading"),
                        t.number(done as f64 / 1e6, 1),
                        t.number(*total as f64 / 1e6, 1)
                    ));
                    ui.add(egui::ProgressBar::new(done as f32 / *total as f32));
                }
            }
            State::Downloaded { version, .. } => {
                ui.label(format!(
                    "{} {version}",
                    t.t("Připraveno k instalaci", "Ready to install")
                ));
                if ui
                    .add_enabled(
                        can_restart,
                        egui::Button::new(t.t("Nainstalovat a restartovat", "Install and restart")),
                    )
                    .clicked()
                    && let State::Downloaded { bytes, version } =
                        std::mem::replace(&mut self.updater.state, State::Installing)
                {
                    self.updater.task = Some(thread::spawn(move || {
                        install::launch(&bytes, &version, false)?;
                        Ok(State::Restart)
                    }));
                }
                if !can_restart {
                    ui.label(t.t(
                        "Před restartem uložte nebo vraťte změny a dokončete práci s databází.",
                        "Save or revert your edits and finish database work before restarting.",
                    ));
                }
            }
            State::Installing => {
                ui.label(t.t("Spouštím instalaci…", "Starting installation…"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn automatic_checks_survive_restart_and_clock_changes() {
        let last = 123456;
        assert!(due(0, last));
        assert!(!due(last, last + DAY - 1));
        assert!(due(last, last + DAY));
        assert!(due(last, last - 1));
    }
}
