//! Keep the database selector beside the instance lock, outside the selected file.
use crate::{
    App, db,
    settings::Settings,
    weather::Lang,
    worker::{Bus, Event},
};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
    thread::{self, JoinHandle},
    time::Duration,
};
use tempfile::NamedTempFile;

const SELECTOR: &str = "database.json";
pub const FILE_NAME: &str = "rosnicka.data";

pub fn startup(root: &Path) -> Result<Option<(PathBuf, Settings)>> {
    match active(root) {
        Ok(archive) => Ok(Some(archive)),
        Err(error) => {
            let answer = rfd::MessageDialog::new()
                .set_title("Rosnička")
                .set_description(format!(
                    "{error:#}\n\nVybrat složku? Pokud v ní chybí {FILE_NAME}, vznikne prázdná databáze.\nChoose a folder? If {FILE_NAME} is missing, an empty database will be created."
                ))
                .set_buttons(rfd::MessageButtons::YesNo)
                .show();
            if answer != rfd::MessageDialogResult::Yes {
                return Ok(None);
            }
            let Some(folder) = rfd::FileDialog::new().pick_folder() else {
                return Ok(None);
            };
            Ok(Some(select(root, &folder, Lang::Cs)?))
        }
    }
}

fn active(root: &Path) -> Result<(PathBuf, Settings)> {
    let selector = root.join(SELECTOR);
    let legacy = if selector.try_exists()? {
        // Never create a replacement history when a remembered drive or file disappears.
        let path: PathBuf = serde_json::from_slice(&fs::read(&selector)?)?;
        ensure!(
            path.is_absolute() && path.is_file(),
            "Databáze není dostupná / Database unavailable. {}",
            path.display()
        );
        if path.file_name().is_some_and(|name| name == FILE_NAME) {
            prepare_archive(&path, Lang::En)?;
            let settings = Settings::load(&path)?;
            return Ok((path, settings));
        }
        path
    } else {
        let path = root.join("weather.sqlite3");
        if root.join(FILE_NAME).try_exists()? || !path.try_exists()? {
            return select(root, root, Lang::Cs);
        }
        path
    };

    // Migrate only the previously active file. Leave the original as a snapshot.
    let path = legacy.with_file_name(FILE_NAME);
    ensure!(
        !path.try_exists()?,
        "Nalezeny dvě databáze / Two databases found.\n{}\n{}",
        legacy.display(),
        path.display()
    );
    create(&path, Lang::Cs, |temp| {
        snapshot(&legacy, temp, Lang::Cs)?;
        db::init(temp)
    })?;
    remember(root, path)
}

fn validated(path: &Path, lang: Lang) -> Result<rusqlite::Connection> {
    let conn = db::open(path)?;
    ensure!(
        !conn.is_readonly("main")?,
        "{}",
        lang.t("Databáze je jen pro čtení.", "Database is read-only.")
    );
    conn.prepare("SELECT key,ts,source,step,value FROM samples LIMIT 0")
        .and_then(|_| conn.prepare("SELECT station,day,through,step,checked FROM fetched LIMIT 0"))
        .context(lang.t("Vyberte databázi Rosničky.", "Choose a Rosnička database."))?;
    Ok(conn)
}

fn prepare_archive(path: &Path, lang: Lang) -> Result<()> {
    // Let SQLite recover before checking the file. Never remove its journals.
    let interrupted = ["-wal", "-journal"].iter().any(|suffix| {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        fs::metadata(name).is_ok_and(|m| m.len() > 0)
    });
    let mut conn = validated(path, lang)?;
    if interrupted {
        db::check(&conn)?;
    }
    db::migrate(&mut conn)
}

fn select(root: &Path, folder: &Path, lang: Lang) -> Result<(PathBuf, Settings)> {
    ensure!(
        folder.is_absolute() && folder.is_dir(),
        "{}",
        lang.t("Vyberte složku.", "Choose a folder.")
    );
    let path = folder.join(FILE_NAME);
    if path.try_exists()? {
        prepare_archive(&path, lang)?;
    } else {
        create(&path, lang, db::init)?;
    }
    remember(root, path)
}

// Write in the destination folder so the completed file can be published without
// overwriting another archive, even if it appeared while the backup was running.
fn create(path: &Path, lang: Lang, write: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    ensure!(path.is_absolute(), "Invalid database path");
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let file = path.with_file_name(format!("{FILE_NAME}{suffix}"));
        ensure!(
            !file.try_exists()?,
            "{} {}",
            lang.t(
                "Soubor již existuje. Vyberte jinou složku.",
                "File already exists. Choose another folder."
            ),
            file.display()
        );
    }
    let folder = path.parent().context("Missing folder")?;
    let tmp = NamedTempFile::new_in(folder)?;
    write(tmp.path())?;
    // Only the main file is renamed. Reject a partial checkpoint instead of
    // publishing a backup that still depends on a temporary WAL filename.
    let conn = validated(tmp.path(), lang)?;
    let busy: i64 = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
    ensure!(busy == 0, "Neúplná databáze / Incomplete database");
    db::check(&conn)?;
    conn.close().map_err(|(_, e)| e)?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path)?;
    #[cfg(unix)]
    fs::File::open(folder)?.sync_all()?;
    Ok(())
}

fn snapshot(source: &Path, dest: &Path, lang: Lang) -> Result<()> {
    let db = validated(source, lang)?;
    // Hold a stable read snapshot. Otherwise a busy station could restart the
    // backup on every commit and delay shutdown indefinitely.
    let tx = db.unchecked_transaction()?;
    tx.query_row("SELECT 1 FROM sqlite_schema LIMIT 1", [], |_| Ok(()))?;
    tx.backup("main", dest, None::<fn(rusqlite::backup::Progress)>)?;
    tx.commit()?;
    Ok(())
}

pub fn backup(source: &Path, folder: &Path, lang: Lang) -> Result<()> {
    create(&folder.join(FILE_NAME), lang, |temp| {
        snapshot(source, temp, lang)
    })
}

fn remember(root: &Path, path: PathBuf) -> Result<(PathBuf, Settings)> {
    let settings = Settings::load(&path)?;
    // Older versions also read the absolute file path from this JSON string.
    let mut file = NamedTempFile::new_in(root)?;
    serde_json::to_writer(&mut file, &path)?;
    file.as_file().sync_all()?;
    file.persist(root.join(SELECTOR))?;
    #[cfg(unix)]
    fs::File::open(root)?.sync_all()?;
    Ok((path, settings))
}

pub struct Storage {
    pub root: PathBuf,
    task: Option<JoinHandle<Result<(PathBuf, Settings)>>>,
    job: Option<JoinHandle<()>>,
}

impl Storage {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            task: None,
            job: None,
        }
    }

    pub fn switching(&self) -> bool {
        self.task.is_some()
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }
}

impl Drop for Storage {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            let _ = task.join();
        }
        if let Some(job) = self.job.take() {
            let _ = job.join();
        }
    }
}

impl App {
    pub fn run_job(&mut self, job: impl FnOnce(&Path) -> Result<Event> + Send + 'static) {
        if !self.storage.busy() && !self.storage.switching() {
            self.storage.job = Some(self.bus.task(job));
        }
    }

    pub fn switch_database(&mut self, folder: PathBuf) {
        let root = self.storage.root.clone();
        let lang = self.edit.lang;
        let listener = self.listener.take();
        self.sync = None;
        self.notice.clear();
        self.error.clear();
        self.storage.task = Some(thread::spawn(move || {
            // Finish accepted LAN writes before switching archives.
            if let Some(listener) = listener {
                listener.stop();
            }
            select(&root, &folder, lang)
        }));
    }

    pub fn poll_storage(&mut self) {
        if self
            .storage
            .job
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
            && self.storage.job.take().unwrap().join().is_err()
        {
            self.error = self
                .edit
                .lang
                .t("Úloha byla přerušena.", "Task interrupted.")
                .into();
        }
        let Some(task) = &self.storage.task else {
            return;
        };
        if !task.is_finished() {
            self.bus
                .ctx
                .request_repaint_after(Duration::from_millis(100));
            return;
        }
        let result = self
            .storage
            .task
            .take()
            .unwrap()
            .join()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("Database task interrupted")));
        match result {
            Ok((path, cfg)) => {
                // A fresh bus discards queued results belonging to the previous file.
                (self.bus, self.events) = Bus::new(self.bus.ctx.clone(), path);
                self.queries = self.bus.reader();
                *self.view = Default::default();
                if self.query.metric >= crate::weather::METRICS.len() {
                    self.query.metric = 0;
                }
                self.query.end = 0;
                self.clear_date();
                self.last_packet = 0;
                self.cleanup = None;
                self.health = Default::default();
                self.edit = cfg.clone();
                self.cfg = cfg;
                self.forecast = Default::default();
                self.bus.ctx.set_theme(self.cfg.theme);
                self.notice = if self.cfg.recovered {
                    self.cfg.recovery_notice()
                } else {
                    self.cfg.lang.t("Databáze přepnuta", "Database switched")
                }
                .into();
                self.refresh();
            }
            Err(err) => self.error = err.to_string(),
        }
        self.configure();
    }
}

#[cfg(test)]
mod compatibility;

#[cfg(test)]
mod tests {
    use super::*;
    fn count(path: &Path) -> Result<i64> {
        Ok(db::open(path)?.query_row("SELECT COUNT(*) FROM samples", [], |r| r.get(0))?)
    }

    #[test]
    fn folder_opens_its_own_archive_or_starts_empty() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let (source, initial) = active(root)?;
        assert_eq!(source, root.join("rosnicka.data"));
        assert!(initial == Settings::default());
        let mut writer = db::open(&source)?;
        db::seed(&mut writer, 1_800_000_000)?;
        let settings = Settings {
            theme: crate::settings::Appearance::Dark,
            location: crate::forecast::Location::new("Sample".into(), 1., 2.),
            provider: crate::forecast::Provider::MetNorway,
            ..Default::default()
        };
        settings.save(&source)?;
        let folder = root.join("přízemí");
        fs::create_dir(&folder)?;
        let (dst, fresh) = select(root, &folder, Lang::En)?;
        assert_eq!(dst, folder.join("rosnicka.data"));
        assert!(fresh == Settings::default());
        assert_eq!(count(&dst)?, 0);
        assert!(count(&source)? > 0);
        assert_eq!(active(root)?.0, dst);

        assert!(select(root, root, Lang::En)?.1 == settings);
        assert!(active(root)?.1 == settings);
        let copy = root.join("copy");
        fs::create_dir(&copy)?;
        backup(&source, &copy, Lang::En)?;
        assert_eq!(active(root)?.0, source);
        assert!(backup(&source, &copy, Lang::En).is_err());
        assert!(backup(&source, &folder, Lang::En).is_err());
        assert_eq!(count(&dst)?, 0);
        let (restored, prefs) = select(root, &copy, Lang::En)?;
        assert_eq!(count(&source)?, count(&restored)?);
        assert!(prefs == settings);
        Ok(())
    }

    #[test]
    fn failed_switch_keeps_selection_and_missing_file_needs_explicit_choice() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let (source, _) = active(root)?;
        let folder = root.join("other");
        fs::create_dir(&folder)?;
        let invalid = folder.join(FILE_NAME);
        fs::write(&invalid, b"not a database")?;
        assert!(select(root, &folder, Lang::En).is_err());
        assert_eq!(fs::read(&invalid)?, b"not a database");
        assert_eq!(active(root)?.0, source);

        fs::remove_file(&invalid)?;
        let wal = folder.join("rosnicka.data-wal");
        fs::write(&wal, b"orphaned")?;
        assert!(select(root, &folder, Lang::En).is_err());
        assert!(!invalid.exists());
        fs::remove_file(wal)?;
        let (selected, _) = select(root, &folder, Lang::En)?;
        fs::remove_file(&selected)?;
        assert!(active(root).is_err());
        assert!(!selected.exists());
        assert_eq!(select(root, &folder, Lang::En)?.0, selected);
        assert_eq!(active(root)?.0, selected);
        Ok(())
    }

    #[test]
    fn custom_filename_migrates_once_including_committed_wal_data() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let folder = root.join("station");
        fs::create_dir(&folder)?;
        let old = folder.join("měření.sqlite3");
        let selector = root.join(SELECTOR);
        fs::write(&selector, serde_json::to_vec(&old)?)?;
        assert!(active(root).is_err());
        assert!(!folder.join(FILE_NAME).exists());
        db::init(&old)?;
        let writer = db::open(&old)?;
        writer.execute("INSERT INTO samples VALUES ('tempf',60,0,0,14.0)", [])?;
        let (path, _) = active(root)?;
        assert_eq!(path, folder.join("rosnicka.data"));
        assert_eq!(count(&path)?, 1);
        assert_eq!(
            serde_json::from_slice::<PathBuf>(&fs::read(selector)?)?,
            path
        );
        db::open(&path)?.execute("INSERT INTO samples VALUES ('tempf',120,0,0,15.0)", [])?;
        assert_eq!(count(&active(root)?.0)?, 2);
        assert_eq!(count(&old)?, 1);
        Ok(())
    }

    #[test]
    fn conflicting_files_require_an_explicit_choice() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let old = root.join("custom.sqlite");
        let existing = root.join(FILE_NAME);
        db::init(&old)?;
        db::init(&existing)?;
        let selector = root.join(SELECTOR);
        let saved = serde_json::to_vec(&old)?;
        fs::write(&selector, &saved)?;
        let before = (fs::read(&old)?, fs::read(&existing)?);
        assert!(active(root).is_err());
        assert_eq!(fs::read(selector)?, saved);
        assert_eq!((fs::read(old)?, fs::read(&existing)?), before);
        assert_eq!(select(root, root, Lang::En)?.0, existing);
        assert_eq!(active(root)?.0, existing);
        Ok(())
    }
}
