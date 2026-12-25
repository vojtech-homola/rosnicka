use crate::{icon, weather::Lang};
use anyhow::Result;
use eframe::egui;
use std::sync::{
    Arc,
    mpsc::{self, Receiver},
};
use tray_icon::{
    Icon, MouseButton, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem},
};

pub enum Command {
    Show,
    Quit,
}
pub struct Tray {
    _icon: TrayIcon,
    show: MenuItem,
    quit: MenuItem,
    pub rx: Receiver<Command>,
}

impl Tray {
    pub fn new(ctx: egui::Context, lang: Lang) -> Result<Self> {
        let menu = Menu::new();
        let show = MenuItem::new("Rosnička", true, None);
        let quit = MenuItem::new("Exit", true, None);
        menu.append_items(&[&show, &quit])?;
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("Rosnička")
            .with_menu_on_left_click(false)
            .with_icon(Icon::from_rgba(icon::pixels(32), 32, 32)?)
            .build()?;
        let (tx, rx) = mpsc::channel();
        let qid = quit.id().clone();
        let wake = ctx.clone();
        let click = tx.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |e| {
            let _ = tx.send(if e.id() == &qid {
                Command::Quit
            } else {
                Command::Show
            });
            wake.request_repaint();
        })));
        TrayIconEvent::set_event_handler(Some(move |e| {
            if matches!(
                e,
                TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                }
            ) {
                let _ = click.send(Command::Show);
                ctx.request_repaint();
            }
        }));
        let tray = Self {
            _icon: icon,
            show,
            quit,
            rx,
        };
        tray.language(lang);
        Ok(tray)
    }
    pub fn language(&self, lang: Lang) {
        self.show
            .set_text(lang.t("Otevřít Rosničku", "Show Rosnička"));
        self.quit.set_text(lang.t("Ukončit", "Exit"));
    }
}
pub fn startup(enabled: bool) -> Result<()> {
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};
    let (run, _) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey(r"Software\Microsoft\Windows\CurrentVersion\Run")?;
    if enabled {
        let command = format!(r#""{}" --background"#, std::env::current_exe()?.display());
        run.set_value("Rosnicka", &command)?;
    } else if let Err(e) = run.delete_value("Rosnicka")
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(e.into());
    }
    Ok(())
}
