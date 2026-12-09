//! The tray icon: Fujin Air keeps running there when the window is closed.
//!
//! - Linux: a StatusNotifierItem over D-Bus (ksni). KDE, Cinnamon, XFCE and
//!   others show it; GNOME needs the AppIndicator extension
//!   (`gnome-shell-extension-appindicator` on Fedora). Without a tray host the
//!   app says so ([`TrayEvent::Ready`] with `false`) and quits on close.
//! - Windows: the notification area (tray-icon). It lives on the main thread,
//!   like the window; winit's event loop pumps its messages.
//!
//! Clicks come back as [`TrayEvent`]s through [`events`]; the app pushes what
//! the menu shows with [`set`].

use std::sync::{Mutex, OnceLock};

use iced::futures::channel::mpsc;
use iced::futures::{stream, Stream, StreamExt};

#[derive(Debug, Clone, PartialEq)]
pub enum TrayEvent {
    /// A tray host is there (true) or not (false).
    Ready(bool),
    /// Left click on the icon: show or hide the window.
    Toggle,
    Show,
    Settings,
    Presence(String),
    /// Desktop notifications on (true) or off.
    Notifications(bool),
    Quit,
}

/// What the tray shows. Labels come translated from the app.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TrayState {
    pub window_open: bool,
    pub unread: usize,
    pub tooltip: String,
    /// None = no status chosen; status entries only when signed in with a key.
    pub presence: Option<String>,
    pub can_sign: bool,
    pub notifications: bool,
    pub labels: Labels,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Labels {
    pub show: String,
    pub hide: String,
    pub status: String,
    /// online, away, dnd, offline (same order as [`PRESENCES`]).
    pub presences: [String; 4],
    pub notifications: String,
    pub settings: String,
    pub quit: String,
}

pub const PRESENCES: [&str; 4] = ["online", "away", "dnd", "offline"];

fn channel() -> &'static (mpsc::UnboundedSender<TrayEvent>, Mutex<Option<mpsc::UnboundedReceiver<TrayEvent>>>) {
    static CH: OnceLock<(mpsc::UnboundedSender<TrayEvent>, Mutex<Option<mpsc::UnboundedReceiver<TrayEvent>>>)> = OnceLock::new();
    CH.get_or_init(|| {
        let (tx, rx) = mpsc::unbounded();
        (tx, Mutex::new(Some(rx)))
    })
}

fn send(e: TrayEvent) {
    let _ = channel().0.unbounded_send(e);
}

/// Brings the window back (a click on a notification).
pub fn request_show() {
    send(TrayEvent::Show);
}

/// Tray clicks, for `Subscription::run`.
pub fn events() -> impl Stream<Item = TrayEvent> {
    match channel().1.lock().ok().and_then(|mut r| r.take()) {
        Some(rx) => rx.boxed(),
        None => stream::pending().boxed(),
    }
}

/// The app icon, square RGBA at `size`, with a red dot when `dot`.
fn icon_rgba(size: u32, dot: bool) -> Vec<u8> {
    let img = image::load_from_memory(crate::ICON_PNG).map(|i| i.to_rgba8()).unwrap_or_else(|_| image::RgbaImage::new(1, 1));
    let mut img = image::imageops::resize(&img, size, size, image::imageops::FilterType::Lanczos3);
    // Round the corners a little, like the app icon elsewhere.
    let r = size as f32 * 0.2;
    for (x, y, p) in img.enumerate_pixels_mut() {
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        let cx = fx.clamp(r, size as f32 - r);
        let cy = fy.clamp(r, size as f32 - r);
        let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
        if d > r {
            let a = (1.0 - (d - r)).clamp(0.0, 1.0);
            p.0[3] = (p.0[3] as f32 * a) as u8;
        }
    }
    if dot {
        let rad = size as f32 * 0.24;
        let (cx, cy) = (size as f32 - rad - 0.5, size as f32 - rad - 0.5);
        for (x, y, p) in img.enumerate_pixels_mut() {
            let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
            if d <= rad {
                let ring = d > rad - size as f32 * 0.06;
                p.0 = if ring { [255, 255, 255, 255] } else { [229, 72, 77, 255] };
            }
        }
    }
    img.into_raw()
}

/* ------------------------------------------------------------------ */
/* Linux: StatusNotifierItem                                           */
/* ------------------------------------------------------------------ */

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use ksni::menu::{CheckmarkItem, MenuItem, RadioGroup, RadioItem, StandardItem, SubMenu};
    use std::sync::mpsc as std_mpsc;

    struct Sni {
        st: TrayState,
        plain: Vec<ksni::Icon>,
        dot: Vec<ksni::Icon>,
    }

    fn argb(size: u32, dot: bool) -> ksni::Icon {
        let mut data = icon_rgba(size, dot);
        for px in data.chunks_exact_mut(4) {
            px.rotate_right(1); // RGBA → ARGB
        }
        ksni::Icon { width: size as i32, height: size as i32, data }
    }

    impl ksni::Tray for Sni {
        fn id(&self) -> String {
            "fujin-air".into()
        }
        fn title(&self) -> String {
            "Fujin Air".into()
        }
        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            if self.st.unread > 0 { self.dot.clone() } else { self.plain.clone() }
        }
        fn tool_tip(&self) -> ksni::ToolTip {
            ksni::ToolTip { title: "Fujin Air".into(), description: self.st.tooltip.clone(), ..Default::default() }
        }
        fn activate(&mut self, _x: i32, _y: i32) {
            send(TrayEvent::Toggle);
        }
        fn watcher_online(&self) {
            send(TrayEvent::Ready(true));
        }
        fn watcher_offline(&self, _reason: ksni::OfflineReason) -> bool {
            send(TrayEvent::Ready(false));
            true
        }
        fn menu(&self) -> Vec<MenuItem<Self>> {
            let l = &self.st.labels;
            let mut items: Vec<MenuItem<Self>> = Vec::new();
            let (label, ev) = if self.st.window_open { (l.hide.clone(), TrayEvent::Toggle) } else { (l.show.clone(), TrayEvent::Show) };
            items.push(StandardItem { label, activate: Box::new(move |_| send(ev.clone())), ..Default::default() }.into());
            items.push(MenuItem::Separator);
            if self.st.can_sign {
                let selected = self.st.presence.as_deref().and_then(|p| PRESENCES.iter().position(|x| *x == p)).unwrap_or(usize::MAX);
                items.push(
                    SubMenu {
                        label: l.status.clone(),
                        submenu: vec![RadioGroup {
                            selected,
                            select: Box::new(|_, i| {
                                if let Some(p) = PRESENCES.get(i) {
                                    send(TrayEvent::Presence(p.to_string()));
                                }
                            }),
                            options: l.presences.iter().map(|p| RadioItem { label: p.clone(), ..Default::default() }).collect(),
                        }
                        .into()],
                        ..Default::default()
                    }
                    .into(),
                );
            }
            let on = self.st.notifications;
            items.push(
                CheckmarkItem { label: l.notifications.clone(), checked: on, activate: Box::new(move |_| send(TrayEvent::Notifications(!on))), ..Default::default() }.into(),
            );
            items.push(StandardItem { label: l.settings.clone(), activate: Box::new(|_| send(TrayEvent::Settings)), ..Default::default() }.into());
            items.push(MenuItem::Separator);
            items.push(StandardItem { label: l.quit.clone(), activate: Box::new(|_| send(TrayEvent::Quit)), ..Default::default() }.into());
            items
        }
    }

    enum Cmd {
        Set(TrayState),
        Stop,
    }

    static CMD: Mutex<Option<std_mpsc::Sender<Cmd>>> = Mutex::new(None);

    /// Starts the tray in its own thread (ksni blocks while talking D-Bus).
    pub fn start(st: TrayState) {
        let mut guard = CMD.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_some() {
            return;
        }
        let (tx, rx) = std_mpsc::channel::<Cmd>();
        *guard = Some(tx);
        std::thread::spawn(move || {
            use ksni::blocking::TrayMethods;
            let tray = Sni { st, plain: vec![argb(32, false), argb(64, false)], dot: vec![argb(32, true), argb(64, true)] };
            let handle = match tray.spawn() {
                Ok(h) => h,
                Err(e) => {
                    crate::console::warn("tray", format!("no tray host: {e}"));
                    send(TrayEvent::Ready(false));
                    *CMD.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    return;
                }
            };
            send(TrayEvent::Ready(true));
            while let Ok(cmd) = rx.recv() {
                match cmd {
                    Cmd::Set(st) => {
                        handle.update(|t| t.st = st);
                    }
                    Cmd::Stop => break,
                }
            }
            handle.shutdown().wait();
        });
    }

    pub fn set(st: TrayState) {
        if let Some(tx) = CMD.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = tx.send(Cmd::Set(st));
        }
    }

    pub fn stop() {
        if let Some(tx) = CMD.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = tx.send(Cmd::Stop);
        }
    }
}

/* ------------------------------------------------------------------ */
/* Windows: notification area                                          */
/* ------------------------------------------------------------------ */

#[cfg(windows)]
mod imp {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};
    use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    struct Win {
        icon: TrayIcon,
        toggle: MenuItem,
        status: Submenu,
        presences: Vec<CheckMenuItem>,
        notifications: CheckMenuItem,
        settings: MenuItem,
        quit: MenuItem,
        plain: tray_icon::Icon,
        dot: tray_icon::Icon,
        st: TrayState,
    }

    thread_local! {
        static WIN: RefCell<Option<Win>> = const { RefCell::new(None) };
    }
    static IDS: Mutex<Option<HashMap<MenuId, usize>>> = Mutex::new(None);
    /// Whether the toggle entry currently means "hide".
    static OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
    static NOTIFY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

    fn icon(dot: bool) -> Option<tray_icon::Icon> {
        tray_icon::Icon::from_rgba(icon_rgba(32, dot), 32, 32).ok()
    }

    pub fn start(st: TrayState) {
        WIN.with(|w| {
            if w.borrow().is_some() {
                return;
            }
            let l = &st.labels;
            let toggle = MenuItem::new(if st.window_open { &l.hide } else { &l.show }, true, None);
            let presences: Vec<CheckMenuItem> =
                l.presences.iter().zip(PRESENCES).map(|(label, p)| CheckMenuItem::new(label, true, st.presence.as_deref() == Some(p), None)).collect();
            let status = Submenu::new(&l.status, st.can_sign);
            for p in &presences {
                let _ = status.append(p);
            }
            let notifications = CheckMenuItem::new(&l.notifications, true, st.notifications, None);
            let settings = MenuItem::new(&l.settings, true, None);
            let quit = MenuItem::new(&l.quit, true, None);
            let menu = Menu::new();
            let _ = menu.append_items(&[&toggle, &PredefinedMenuItem::separator(), &status, &notifications, &settings, &PredefinedMenuItem::separator(), &quit]);
            let (Some(plain), Some(dot)) = (icon(false), icon(true)) else {
                send(TrayEvent::Ready(false));
                return;
            };
            let built = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false)
                .with_tooltip(&st.tooltip)
                .with_icon(if st.unread > 0 { dot.clone() } else { plain.clone() })
                .build();
            let icon = match built {
                Ok(i) => i,
                Err(e) => {
                    crate::console::warn("tray", format!("tray icon failed: {e}"));
                    send(TrayEvent::Ready(false));
                    return;
                }
            };
            // Menu ids → what they mean: 0 toggle, 1..=4 presences, 5 notifications, 6 settings, 7 quit.
            let mut ids = HashMap::new();
            ids.insert(toggle.id().clone(), 0);
            for (i, p) in presences.iter().enumerate() {
                ids.insert(p.id().clone(), 1 + i);
            }
            ids.insert(notifications.id().clone(), 5);
            ids.insert(settings.id().clone(), 6);
            ids.insert(quit.id().clone(), 7);
            *IDS.lock().unwrap_or_else(|e| e.into_inner()) = Some(ids);
            OPEN.store(st.window_open, std::sync::atomic::Ordering::Relaxed);
            NOTIFY.store(st.notifications, std::sync::atomic::Ordering::Relaxed);
            MenuEvent::set_event_handler(Some(std::sync::Arc::new(|e: MenuEvent| {
                let which = IDS.lock().ok().and_then(|m| m.as_ref().and_then(|m| m.get(e.id()).copied()));
                match which {
                    Some(0) if OPEN.load(std::sync::atomic::Ordering::Relaxed) => send(TrayEvent::Toggle),
                    Some(0) => send(TrayEvent::Show),
                    Some(i @ 1..=4) => send(TrayEvent::Presence(PRESENCES[i - 1].to_string())),
                    Some(5) => send(TrayEvent::Notifications(!NOTIFY.load(std::sync::atomic::Ordering::Relaxed))),
                    Some(6) => send(TrayEvent::Settings),
                    Some(7) => send(TrayEvent::Quit),
                    _ => {}
                }
            })));
            TrayIconEvent::set_event_handler(Some(|e: TrayIconEvent| {
                if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                    send(TrayEvent::Toggle);
                }
            }));
            *w.borrow_mut() = Some(Win { icon, toggle, status, presences, notifications, settings, quit, plain, dot, st });
            send(TrayEvent::Ready(true));
        });
    }

    pub fn set(st: TrayState) {
        WIN.with(|w| {
            let mut w = w.borrow_mut();
            let Some(win) = w.as_mut() else { return };
            let l = &st.labels;
            if win.st.window_open != st.window_open || win.st.labels != st.labels {
                win.toggle.set_text(if st.window_open { &l.hide } else { &l.show });
            }
            if win.st.labels != st.labels {
                win.status.set_text(&l.status);
                for (item, label) in win.presences.iter().zip(&l.presences) {
                    item.set_text(label);
                }
                win.notifications.set_text(&l.notifications);
                win.settings.set_text(&l.settings);
                win.quit.set_text(&l.quit);
            }
            win.status.set_enabled(st.can_sign);
            for (item, p) in win.presences.iter().zip(PRESENCES) {
                item.set_checked(st.presence.as_deref() == Some(p));
            }
            win.notifications.set_checked(st.notifications);
            if (win.st.unread > 0) != (st.unread > 0) {
                let _ = win.icon.set_icon(Some(if st.unread > 0 { win.dot.clone() } else { win.plain.clone() }));
            }
            if win.st.tooltip != st.tooltip {
                let _ = win.icon.set_tooltip(Some(&st.tooltip));
            }
            OPEN.store(st.window_open, std::sync::atomic::Ordering::Relaxed);
            NOTIFY.store(st.notifications, std::sync::atomic::Ordering::Relaxed);
            win.st = st;
        });
    }

    pub fn stop() {
        WIN.with(|w| {
            w.borrow_mut().take();
        });
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod imp {
    use super::*;
    pub fn start(_: TrayState) {
        send(TrayEvent::Ready(false));
    }
    pub fn set(_: TrayState) {}
    pub fn stop() {}
}

pub use imp::{set, start, stop};

/* ------------------------------------------------------------------ */
/* Start with the computer                                             */
/* ------------------------------------------------------------------ */

/// Command line flag: start without a window (in the tray).
pub const HIDDEN_FLAG: &str = "--hidden";

/// Turns starting at login on or off. Linux: ~/.config/autostart, Windows:
/// the Run key of the current user.
pub fn set_autostart(on: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const NO_WINDOW: u32 = 0x0800_0000;
        let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
        let mut cmd = std::process::Command::new("reg");
        if on {
            cmd.args(["add", key, "/v", "Fujin Air", "/t", "REG_SZ", "/f", "/d", &format!("\"{}\" {HIDDEN_FLAG}", exe.display())]);
        } else {
            cmd.args(["delete", key, "/v", "Fujin Air", "/f"]);
        }
        let out = cmd.creation_flags(NO_WINDOW).output().map_err(|e| e.to_string())?;
        if !out.status.success() && on {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let dir = directories::BaseDirs::new().ok_or("no home folder")?.config_dir().join("autostart");
        let file = dir.join("fujin-air.desktop");
        if !on {
            let _ = std::fs::remove_file(&file);
            return Ok(());
        }
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let entry = format!(
            "[Desktop Entry]\nType=Application\nName=Fujin Air\nExec=\"{}\" {HIDDEN_FLAG}\nIcon=fujin-air\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
            exe.display()
        );
        std::fs::write(&file, entry).map_err(|e| e.to_string())
    }
}

/// Whether starting at login is switched on (looks at the system, not settings).
pub fn autostart_on() -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("reg")
            .args(["query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run", "/v", "Fujin Air"])
            .creation_flags(0x0800_0000)
            .output()
            .is_ok_and(|o| o.status.success())
    }
    #[cfg(not(windows))]
    {
        directories::BaseDirs::new().is_some_and(|b| b.config_dir().join("autostart/fujin-air.desktop").exists())
    }
}

/* ------------------------------------------------------------------ */
/* Linux: menu entry and icon                                          */
/* ------------------------------------------------------------------ */

/// Marks menu entries the app wrote itself (those it may update).
#[cfg(target_os = "linux")]
const MANAGED: &str = "X-Fujin-Air-Managed=true";

/// Puts "Fujin Air" with its icon into the app menu (GNOME activities, dock):
/// ~/.local/share/applications/fujin-air.desktop and hicolor icons. Leaves an
/// entry made by install.sh or a package alone; refreshes its own entry when
/// the program moved. `force` writes it even when one exists.
#[cfg(target_os = "linux")]
pub fn ensure_menu_entry(force: bool) -> Result<bool, String> {
    let base = directories::BaseDirs::new().ok_or("no home folder")?;
    let data = base.data_dir().to_path_buf();
    let mut wrote_icons = false;
    for size in [48u32, 128, 256, 512] {
        let dir = data.join(format!("icons/hicolor/{size}x{size}/apps"));
        let file = dir.join("fujin-air.png");
        if file.exists() && !force {
            continue;
        }
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let rgba = icon_rgba(size, false);
        let img = image::RgbaImage::from_raw(size, size, rgba).ok_or("icon")?;
        img.save_with_format(&file, image::ImageFormat::Png).map_err(|e| e.to_string())?;
        wrote_icons = true;
    }
    let apps = data.join("applications");
    let file = apps.join("fujin-air.desktop");
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let system = ["/usr/share/applications/fujin-air.desktop", "/usr/local/share/applications/fujin-air.desktop"].iter().any(|p| std::path::Path::new(p).exists());
    let existing = std::fs::read_to_string(&file).ok();
    let ours = existing.as_deref().is_some_and(|e| e.contains(MANAGED));
    let exec_line = format!("Exec=\"{}\"", exe.display());
    let needed = force || (existing.is_none() && !system) || (ours && !existing.as_deref().is_some_and(|e| e.contains(&exec_line)));
    if needed {
        std::fs::create_dir_all(&apps).map_err(|e| e.to_string())?;
        let entry = format!(
            "[Desktop Entry]\nType=Application\nName=Fujin Air\nGenericName=Nostr client\nComment=Groups, messages, feeds and live streams on Nostr\n{exec_line}\nIcon=fujin-air\nTerminal=false\nCategories=Network;InstantMessaging;Chat;\nStartupWMClass=fujin-air\nStartupNotify=true\n{MANAGED}\n"
        );
        std::fs::write(&file, entry).map_err(|e| e.to_string())?;
    }
    if needed || wrote_icons {
        let _ = std::process::Command::new("update-desktop-database").arg(&apps).output();
        let _ = std::process::Command::new("gtk-update-icon-cache").args(["-q", "-t"]).arg(data.join("icons/hicolor")).output();
    }
    Ok(needed)
}

/// Whether the desktop is GNOME (it needs an extension for tray icons).
pub fn is_gnome() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.to_uppercase().contains("GNOME"))
}
