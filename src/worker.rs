use crate::{
    cloud::{self, Keys},
    db::{self, Query, View},
    sd,
    weather::*,
};
use anyhow::{Result, ensure};
use axum::{
    Router,
    body::Bytes,
    extract::{ConnectInfo, DefaultBodyLimit},
    http::StatusCode,
    routing::post,
};
use serde::{Deserialize, Serialize};
use std::{
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
    time::Duration,
};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub lang: Lang,
    pub dark: bool,
    pub port: u16,
    pub listen: bool,
    pub ip: String,
    pub tray: bool,
    pub startup: bool,
    pub cloud: bool,
    pub mac: String,
    pub days: i64,
    pub zone: String,
    pub interval: i64,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            lang: Lang::Cs,
            dark: false,
            port: 8080,
            listen: false,
            ip: String::new(),
            tray: true,
            startup: false,
            cloud: false,
            mac: String::new(),
            days: 90,
            zone: "Europe/Prague".into(),
            interval: 1,
        }
    }
}
impl Settings {
    pub fn load(path: &Path) -> Result<Self> {
        use rusqlite::OptionalExtension;
        let db = db::open(path)?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS prefs(id INTEGER PRIMARY KEY, json TEXT NOT NULL)",
        )?;
        let text: Option<String> = db
            .query_row("SELECT json FROM prefs WHERE id=1", [], |r| r.get(0))
            .optional()?;
        Ok(text
            .map(|s| serde_json::from_str(&s))
            .transpose()?
            .unwrap_or_default())
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        db::open(path)?.execute(
            "INSERT OR REPLACE INTO prefs VALUES(1,?)",
            [serde_json::to_string(self)?],
        )?;
        Ok(())
    }
    pub fn validate(&self, keys: &Keys) -> Result<()> {
        let t = self.lang;
        ensure!(
            !self.listen
                || (self.port != 0 && (self.ip.is_empty() || self.ip.parse::<Ipv4Addr>().is_ok())),
            "{}",
            t.t("Zkontrolujte IP a port.", "Check the IP and port.")
        );
        ensure!(
            self.zone.parse::<chrono_tz::Tz>().is_ok(),
            "{}",
            t.t("Neplatné časové pásmo.", "Invalid time zone.")
        );
        ensure!(
            !self.cloud
                || (self.mac.split(':').count() == 6
                    && self
                        .mac
                        .split(':')
                        .all(|s| s.len() == 2 && s.chars().all(|c| c.is_ascii_hexdigit()))
                    && !keys.app.is_empty()
                    && !keys.api.is_empty()),
            "{}",
            t.t(
                "Vyplňte MAC adresu a oba klíče.",
                "Enter the MAC address and both keys."
            )
        );
        Ok(())
    }
}

pub enum Event {
    Changed,
    Received(i64),
    View(Box<View>),
    Failed(String),
    Preview(sd::Preview),
    Imported(usize),
    Compacted(usize),
    BackedUp,
    Listener(Result<u16, String>),
    Sync(usize, usize, usize),
    SyncError(String),
}
#[derive(Clone)]
pub struct Bus {
    tx: Sender<Event>,
    pub ctx: eframe::egui::Context,
    pub path: Arc<PathBuf>,
}
impl Bus {
    pub fn new(ctx: eframe::egui::Context, path: PathBuf) -> (Self, Receiver<Event>) {
        let (tx, rx) = mpsc::channel();
        (
            Self {
                ctx,
                tx,
                path: Arc::new(path),
            },
            rx,
        )
    }
    pub fn send(&self, event: Event) {
        if self.tx.send(event).is_ok() {
            self.ctx.request_repaint();
        }
    }
    pub fn task(&self, job: impl FnOnce(&Path) -> Result<Event> + Send + 'static) {
        let bus = self.clone();
        std::thread::spawn(move || {
            bus.send(job(&bus.path).unwrap_or_else(|e| Event::Failed(e.to_string())))
        });
    }
    pub fn reader(&self) -> Sender<Query> {
        let (tx, rx) = mpsc::channel();
        let bus = self.clone();
        std::thread::spawn(move || {
            while let Ok(query) = rx.recv() {
                let q = rx.try_iter().last().unwrap_or(query);
                match db::open(&bus.path).and_then(|db| db::view(&db, q, now())) {
                    Ok(view) => bus.send(Event::View(Box::new(view))),
                    Err(e) => bus.send(Event::Failed(e.to_string())),
                }
            }
        });
        tx
    }
}

pub struct Listener {
    stop: tokio::sync::oneshot::Sender<()>,
    thread: std::thread::JoinHandle<()>,
}
impl Listener {
    pub fn stop(self) {
        let _ = self.stop.send(());
        let _ = self.thread.join();
    }
    pub fn start(bus: Bus, cfg: &Settings) -> Self {
        Self::bind(bus, cfg, Ipv4Addr::UNSPECIFIED)
    }

    fn bind(bus: Bus, cfg: &Settings, host: Ipv4Addr) -> Self {
        let (stop, rx) = tokio::sync::oneshot::channel();
        let port = cfg.port;
        let only = cfg.ip.parse::<Ipv4Addr>().ok();
        let thread = std::thread::spawn(move || {
            let run = || -> Result<()> {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                rt.block_on(async {
                    let listener=tokio::net::TcpListener::bind((host,port)).await?;
                    bus.send(Event::Listener(Ok(listener.local_addr()?.port())));
                    let tx=bus.clone();
                    let endpoint=move |ConnectInfo(peer):ConnectInfo<SocketAddr>,body:Bytes|{
                        receive(tx.clone(),peer,only,body)
                    };
                    let app=Router::new().route("/data/report/",post(endpoint))
                        .layer(DefaultBodyLimit::max(32*1024));
                    tokio::select!{
                        _=rx=>Ok(()),
                        r=axum::serve(listener,app.into_make_service_with_connect_info::<SocketAddr>())=>Ok(r?)
                    }
                })
            };
            if let Err(e) = run() {
                bus.send(Event::Listener(Err(e.to_string())));
            }
        });
        Self { stop, thread }
    }
}

async fn receive(bus: Bus, peer: SocketAddr, only: Option<Ipv4Addr>, body: Bytes) -> StatusCode {
    let std::net::IpAddr::V4(ip) = peer.ip() else {
        return StatusCode::FORBIDDEN;
    };
    if !(ip.is_private() || ip.is_loopback()) || only.is_some_and(|allowed| ip != allowed) {
        return StatusCode::FORBIDDEN;
    }
    let at = now();
    let samples = packet(&body, at);
    if samples.is_empty() {
        return StatusCode::BAD_REQUEST;
    }
    let path = bus.path.clone();
    match tokio::task::spawn_blocking(move || db::insert(&mut db::open(&path)?, &samples)).await {
        Ok(Ok(_)) => {
            bus.send(Event::Received(at));
            StatusCode::OK
        }
        _ => {
            bus.send(Event::Failed("SQLite".into()));
            StatusCode::INTERNAL_SERVER_ERROR
        }
    }
}

pub struct Sync {
    tx: Sender<bool>,
}
impl Sync {
    pub fn request(&self, force: bool) {
        let _ = self.tx.send(force);
    }
    pub fn start(bus: Bus, cfg: Settings, keys: Keys) -> Self {
        let (tx, rx) = mpsc::channel::<bool>();
        std::thread::spawn(move || {
            let mut force = false;
            let mut backoff = 30;
            'sync: loop {
                let mut run = || -> Result<bool> {
                    let mut db = db::open(&bus.path)?;
                    let windows = cloud::plan(&db, &cfg.mac, now(), cfg.days, force)?;
                    let client = cloud::client()?;
                    let mut total = 0;
                    let mut failed = None;
                    bus.send(Event::Sync(0, windows.len(), 0));
                    for (i, w) in windows.iter().enumerate() {
                        // Disconnected means settings changed. Stop before saving any more responses.
                        match rx.try_recv() {
                            Err(mpsc::TryRecvError::Disconnected) => return Ok(false),
                            Ok(true) => {
                                force = true;
                                return Ok(true);
                            }
                            _ => (),
                        }
                        let data = cloud::fetch(&client, &keys, &cfg.mac, *w);
                        match rx.recv_timeout(Duration::from_millis(1100)) {
                            Ok(true) => {
                                force = true;
                                return Ok(true);
                            }
                            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(false),
                            _ => (),
                        }
                        let data = match data {
                            Ok(d) => d,
                            Err(e) if failed.is_none() && windows.len() > 1 => {
                                failed = Some(e);
                                continue;
                            }
                            Err(e) => return Err(e),
                        };
                        total += cloud::store(&mut db, &cfg.mac, *w, &data)?;
                        bus.send(Event::Sync(i + 1, windows.len(), total));
                        if i == 0 || i % 10 == 9 || i + 1 == windows.len() {
                            bus.send(Event::Changed);
                        }
                    }
                    if let Some(e) = failed {
                        return Err(e);
                    }
                    Ok(false)
                };
                let delay = match run() {
                    Ok(true) => continue,
                    Err(e) => {
                        bus.send(Event::SyncError(e.to_string()));
                        let wait = backoff;
                        backoff = (backoff * 2).min(900);
                        wait
                    }
                    Ok(false) => {
                        backoff = 30;
                        3600
                    }
                };
                force = false;
                let start = now();
                let mut last = start;
                loop {
                    match rx.recv_timeout(Duration::from_secs(30)) {
                        Ok(f) => {
                            force = f;
                            continue 'sync;
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        _ => (),
                    }
                    let at = now();
                    if at - last > 90 || at - start >= delay {
                        continue 'sync;
                    }
                    last = at;
                }
            }
        });
        Self { tx }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_upload_round_trip() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("archive");
        db::init(&path)?;
        let cfg = Settings {
            port: 0,
            ip: Ipv4Addr::LOCALHOST.to_string(),
            ..Settings::default()
        };
        let (bus, rx) = Bus::new(Default::default(), path.clone());
        let server = Listener::bind(bus, &cfg, Ipv4Addr::LOCALHOST);
        let Ok(Event::Listener(Ok(port))) = rx.recv_timeout(Duration::from_secs(5)) else {
            anyhow::bail!("no listener")
        };
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()?;
        let url = format!("http://127.0.0.1:{port}/data/report/");
        let stamp = chrono::Utc::now().format("%Y-%m-%d+%H:%M:%S");
        let body = format!("dateutc={stamp}&tempf=50&humidity=70&windgustmph=12.4");
        for _ in 0..2 {
            assert_eq!(
                client.post(&url).body(body.clone()).send()?.status(),
                StatusCode::OK
            );
        }
        assert_eq!(
            client.post(&url).body("tempf=--").send()?.status(),
            StatusCode::BAD_REQUEST
        );
        server.stop();
        let db = db::open(&path)?;
        let view = db::view(
            &db,
            Query {
                metric: 0,
                span: db::DAY,
                end: 0,
            },
            now(),
        )?;
        assert_eq!(view.chart.len(), 1);
        assert_eq!(view.latest["tempf"].value, 10.0);
        assert_eq!(view.latest["humidity"].value, 70.0);
        Ok(())
    }
}
