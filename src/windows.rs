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

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Show,
    Quit,
}

const SHOW: &str = "rosnicka.show";
const QUIT: &str = "rosnicka.quit";

// tray-icon installs its click handler only once per process. Keep the queue
// alive for the window's lifetime, even when the icon is removed and recreated.
pub fn commands(ctx: egui::Context) -> Receiver<Command> {
    let (tx, rx) = mpsc::channel();
    let wake = ctx.clone();
    let click = tx.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |e| {
        let command = match e.id().as_ref() {
            SHOW => Command::Show,
            QUIT => Command::Quit,
            _ => return,
        };
        let _ = tx.send(command);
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
    rx
}

pub struct Tray {
    _icon: TrayIcon,
    show: MenuItem,
    quit: MenuItem,
}

fn menu_items() -> (MenuItem, MenuItem) {
    (
        MenuItem::with_id(SHOW, "Rosnička", true, None),
        MenuItem::with_id(QUIT, "Exit", true, None),
    )
}

impl Tray {
    pub fn new(lang: Lang) -> Result<Self> {
        let menu = Menu::new();
        let (show, quit) = menu_items();
        menu.append_items(&[&show, &quit])?;
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("Rosnička")
            .with_menu_on_left_click(false)
            .with_icon(Icon::from_rgba(icon::pixels(32), 32, 32)?)
            .build()?;
        let tray = Self {
            _icon: icon,
            show,
            quit,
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

#[test]
fn menu_commands_survive_recreation() {
    let queue = commands(egui::Context::default());
    let handler = MenuEvent::set_event_handler(None).unwrap();
    // Exercise event dispatch without requiring an interactive Windows shell.
    for _ in 0..2 {
        let (show, quit) = menu_items();
        for item in [&show, &quit] {
            handler(MenuEvent {
                id: item.id().clone(),
            });
        }
        assert_eq!(queue.try_recv().unwrap(), Command::Show);
        assert_eq!(queue.try_recv().unwrap(), Command::Quit);
    }
}
