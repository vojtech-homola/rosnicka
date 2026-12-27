//! On-demand public weather feeds. Never include request URLs (location) in errors.
use crate::weather::now;
use anyhow::{Result, ensure};
use eframe::egui;
use reqwest::blocking::{Client, RequestBuilder};
use std::{
    io::Read,
    thread::{self, JoinHandle},
    time::Duration,
};

pub fn client() -> Result<Client> {
    Ok(Client::builder()
        .user_agent(concat!(
            "Rosnicka/",
            env!("CARGO_PKG_VERSION"),
            " (",
            env!("CARGO_PKG_REPOSITORY"),
            ")"
        ))
        .timeout(Duration::from_secs(15))
        .https_only(true)
        .build()?)
}

pub fn bytes(request: RequestBuilder) -> Result<Vec<u8>> {
    const LIMIT: u64 = 4 * 1024 * 1024;
    let mut buf = Vec::new();
    request
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(reqwest::Error::without_url)?
        .take(LIMIT + 1)
        .read_to_end(&mut buf)?;
    ensure!(buf.len() as u64 <= LIMIT, "Response too large");
    Ok(buf)
}

pub struct Feed<T> {
    pub data: Option<T>,
    pub updated: i64,
    pub failed: bool,
    attempted: i64,
    task: Option<JoinHandle<Result<T>>>,
}
impl<T> Default for Feed<T> {
    fn default() -> Self {
        Self {
            data: None,
            updated: 0,
            failed: false,
            attempted: 0,
            task: None,
        }
    }
}
impl<T: Send + 'static> Feed<T> {
    pub fn loading(&self) -> bool {
        self.task.is_some()
    }

    pub fn due(&self, interval: i64) -> bool {
        !self.loading()
            && (self.attempted == 0 || self.attempted > now() || now() - self.attempted >= interval)
    }

    pub fn load(&mut self, job: impl FnOnce() -> Result<T> + Send + 'static) {
        self.failed = false;
        self.attempted = now();
        self.task = Some(thread::spawn(job));
    }

    // Keep the last good result visible if a refresh fails.
    pub fn poll(&mut self, ctx: &egui::Context) -> bool {
        let Some(task) = &self.task else { return false };
        if !task.is_finished() {
            ctx.request_repaint_after(Duration::from_millis(150));
            return false;
        }
        match self.task.take().unwrap().join() {
            Ok(Ok(data)) => {
                self.updated = self.attempted;
                self.data = Some(data);
                true
            }
            _ => {
                self.failed = true;
                false
            }
        }
    }
}
