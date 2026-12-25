#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod cloud;
mod db;
mod icon;
mod sd;
mod ui;
mod weather;
#[cfg(windows)]
mod windows;
mod worker;

use anyhow::Result;
use cloud::Keys;
use db::{DAY, Query, View};
use eframe::egui;
use std::{
    path::PathBuf,
    sync::mpsc::{Receiver, Sender},
    time::Duration,
};
use weather::*;
use worker::{Bus, Event, Settings};

fn main() {
    if let Err(e) = run() {
        eprintln!("{e:#}");
        rfd::MessageDialog::new()
            .set_title("Rosnička")
            .set_description(format!("{e:#}"))
            .set_level(rfd::MessageLevel::Error)
            .show();
        std::process::exit(1);
    }
}
fn run() -> Result<()> {
    let preview = std::env::args_os().any(|a| a == "--preview");
    let tmp = preview.then(tempfile::tempdir).transpose()?;
    let dir = if let Some(tmp) = &tmp {
        tmp.path().into()
    } else if let Some(dir) = std::env::var_os("ROSNICKA_DATA_DIR") {
        PathBuf::from(dir)
    } else {
        directories::ProjectDirs::from("", "", "Rosnicka")
            .ok_or_else(|| anyhow::anyhow!("AppData"))?
            .data_local_dir()
            .to_owned()
    };
    std::fs::create_dir_all(&dir)?;
    let guard = std::fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("instance.lock"))?;
    match guard.try_lock() {
        Ok(()) => {
            let _ = std::fs::remove_file(dir.join("show"));
        }
        Err(std::fs::TryLockError::WouldBlock) => {
            std::fs::write(dir.join("show"), [])?;
            return Ok(());
        }
        Err(e) => return Err(e.into()),
    }
    let path = dir.join("weather.sqlite3");
    db::init(&path)?;
    if preview {
        db::seed(&mut db::open(&path)?, now())?;
    }
    let settings = Settings::load(&path)?;
    let native = egui::IconData {
        rgba: icon::pixels(128),
        width: 128,
        height: 128,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Rosnička")
            .with_inner_size([1160., 815.])
            .with_min_inner_size([820., 580.])
            .with_icon(native),
        ..Default::default()
    };
    eframe::run_native(
        "Rosnička",
        options,
        Box::new(move |cc| {
            Ok(Box::new(App::new(
                cc.egui_ctx.clone(),
                path,
                settings,
                preview,
            )))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Overview,
    History,
    Archive,
    Settings,
}

struct App {
    bus: Bus,
    events: Receiver<Event>,
    queries: Sender<Query>,
    cfg: Settings,
    edit: Settings,
    keys: Keys,
    preview: bool,
    view: Box<View>,
    query: Query,
    page: Page,
    notice: String,
    error: String,
    listener: Option<worker::Listener>,
    port: Option<u16>,
    listen_error: String,
    last_packet: i64,
    sync: Option<worker::Sync>,
    progress: Option<(usize, usize, usize)>,
    sync_error: String,
    pending: Option<sd::Preview>,
    busy: bool,
    confirm: bool,
    date: String,
    brand: egui::TextureHandle,
    #[cfg(windows)]
    tray: Option<windows::Tray>,
    #[cfg(windows)]
    tray_commands: Receiver<windows::Command>,
    #[cfg(windows)]
    hide_frames: u8,
}
impl App {
    fn new(ctx: egui::Context, path: PathBuf, cfg: Settings, preview: bool) -> Self {
        ui::setup(&ctx, cfg.dark);
        let brand = ctx.load_texture(
            "frog",
            egui::ColorImage::from_rgba_unmultiplied([96, 96], &icon::pixels(96)),
            Default::default(),
        );
        let (bus, events) = Bus::new(ctx, path);
        let queries = bus.reader();
        #[cfg(windows)]
        let background = cfg.tray && std::env::args_os().any(|a| a == "--background");
        let mut app = Self {
            keys: if preview {
                Keys::default()
            } else {
                Keys::load()
            },
            cfg: cfg.clone(),
            edit: cfg,
            preview,
            view: Box::default(),
            query: Query {
                metric: 0,
                span: DAY,
                end: 0,
            },
            page: Page::Overview,
            #[cfg(windows)]
            tray_commands: windows::commands(bus.ctx.clone()),
            bus,
            queries,
            events,
            listener: None,
            port: None,
            listen_error: String::new(),
            last_packet: 0,
            sync: None,
            progress: None,
            sync_error: String::new(),
            notice: String::new(),
            error: String::new(),
            pending: None,
            busy: false,
            confirm: false,
            date: String::new(),
            brand,
            #[cfg(windows)]
            tray: None,
            #[cfg(windows)]
            hide_frames: if background { 3 } else { 0 },
        };
        app.configure();
        app.refresh();
        app
    }
    fn configure(&mut self) {
        if self.preview {
            return;
        }
        if let Some(listener) = self.listener.take() {
            listener.stop();
        }
        self.listen_error.clear();
        self.port = None;
        self.listener = self
            .cfg
            .listen
            .then(|| worker::Listener::start(self.bus.clone(), &self.cfg));
        self.sync = None;
        self.sync_error.clear();
        self.progress = None;
        if self.cfg.cloud {
            match self.cfg.validate(&self.keys) {
                Ok(()) => {
                    self.sync = Some(worker::Sync::start(
                        self.bus.clone(),
                        self.cfg.clone(),
                        self.keys.clone(),
                    ))
                }
                Err(e) => self.sync_error = e.to_string(),
            }
        }
        #[cfg(windows)]
        {
            if !self.cfg.tray {
                self.tray = None;
            } else if let Some(tray) = &self.tray {
                tray.language(self.cfg.lang);
            } else {
                match windows::Tray::new(self.cfg.lang) {
                    Ok(t) => self.tray = Some(t),
                    Err(e) => self.error = e.to_string(),
                }
            }
        }
    }
    fn save(&mut self) -> Result<()> {
        self.edit.mac = self.edit.mac.trim().replace('-', ":").to_ascii_uppercase();
        self.edit.validate(&self.keys)?;
        #[cfg(windows)]
        if !self.preview {
            self.keys.save()?;
            windows::startup(self.edit.startup)?;
        }
        self.edit.save(&self.bus.path)?;
        self.cfg = self.edit.clone();
        self.configure();
        self.notice = self
            .cfg
            .lang
            .t("Nastavení uloženo", "Saved settings")
            .into();
        Ok(())
    }
    fn refresh(&self) {
        let _ = self.queries.send(self.query);
    }
    fn show(&mut self, ctx: &egui::Context) {
        #[cfg(windows)]
        {
            self.hide_frames = 0;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }
    fn events(&mut self) {
        let t = self.edit.lang;
        let mut changed = false;
        for event in self.events.try_iter() {
            match event {
                Event::Received(at) => {
                    if at - self.last_packet > 600
                        && self.last_packet > 0
                        && let Some(s) = &self.sync
                    {
                        s.request(false);
                    }
                    self.last_packet = at;
                    changed = true;
                }
                Event::Changed => changed = true,
                Event::Listener(Ok(port)) => self.port = Some(port),
                Event::Listener(Err(e)) => self.listen_error = e,
                Event::Failed(s) => {
                    self.error = s;
                    self.busy = false;
                }
                Event::View(v) => {
                    if v.query == self.query {
                        self.view = v
                    }
                }
                Event::Preview(p) => {
                    self.pending = Some(p);
                    self.busy = false;
                }
                Event::Imported(n) => {
                    self.notice = format!("{} ∙ {n}", t.t("Přidáno hodnot", "Values added"));
                    changed = true;
                    self.busy = false;
                }
                Event::Compacted(n) => {
                    self.notice = format!("{} ∙ {n}", t.t("Sloučeno hodnot", "Values compacted"));
                    changed = true;
                    self.busy = false;
                }
                Event::BackedUp => {
                    self.notice = t.t("Uloženo", "Saved").into();
                    self.busy = false;
                }
                Event::Sync(i, n, k) => {
                    self.progress = Some((i, n, k));
                    self.sync_error.clear();
                }
                Event::SyncError(e) => {
                    self.sync_error = e;
                    self.progress = None;
                }
            }
        }
        if changed {
            self.refresh();
        }
    }
}
impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.events();
        ctx.request_repaint_after(Duration::from_secs(1));
        let activate = std::fs::remove_file(self.bus.path.with_file_name("show")).is_ok();
        #[cfg(windows)]
        if self.tray.is_some() {
            use egui::ViewportCommand as V;
            let mut show = activate;
            for command in self.tray_commands.try_iter() {
                match command {
                    windows::Command::Quit => {
                        self.tray = None;
                        ctx.send_viewport_cmd(V::Close);
                        return;
                    }
                    windows::Command::Show => show = true,
                }
            }
            let closing = ctx.input(|i| i.viewport().close_requested());
            if closing {
                ctx.send_viewport_cmd(V::CancelClose);
            }
            if show {
                self.show(ctx);
            } else if closing || self.hide_frames > 0 {
                self.hide_frames = self.hide_frames.saturating_sub(1);
                ctx.send_viewport_cmd(V::Visible(false));
                ctx.request_repaint();
            }
            return;
        }
        if activate {
            self.show(ctx);
        }
    }
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.content(ui);
    }
}
