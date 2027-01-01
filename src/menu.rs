//! The right-click menu and the dialogs it opens.
use windows::Win32::Foundation::POINT;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCSTR, Result, w};

use crate::picker::{PANEL, Picker};
use crate::settings::{self, ClockBackground, Settings, Theme};
use crate::theme::{against_wallpaper, mix, rgb, to_rgb};
use crate::sources::Toast;
use crate::wallpaper;
use crate::{App, CARD, PILL_HEIGHT, View, pill_corner};

const QUIT: usize = 1;
const LOCATION: usize = 2;
const WIRELESS_MOUSE: usize = 3;
const PIN: usize = 4;
const CARDS: usize = 5;
const NOTIFICATIONS: usize = 6;
const NOTIFY_ALWAYS: usize = 7;
const AUTOSTART: usize = 8;
const CLOCK_THEME: usize = 10;
const CLOCK_COLOR: usize = 11;
const CLOCK_IMAGE: usize = 12;
const THEME_SOLID: usize = 20;
const THEME_GRADIENT: usize = 21;
const THEME_WALLPAPER: usize = 22;
const MONITOR: usize = 200;

/// What the open colour picker changes.
#[derive(Clone, Copy, PartialEq)]
pub enum Target {
    Solid,
    Clock,
    /// Index of a gradient colour
    Gradient(usize),
}

pub struct Picking {
    picker: Picker,
    pub target: Target,
    /// What Cancel goes back to
    before: Settings,
}

/// The picker goes below the island, or above it when there is no room.
fn picker_corner(island: (f32, f32), size: (f32, f32), screen: (f32, f32)) -> (f32, f32) {
    const GAP: f32 = 12.0;
    let below = island.1 + size.1 + GAP;
    let y = if below + PANEL.1 <= screen.1 { below } else { island.1 - GAP - PANEL.1 };
    let x = island.0 + (size.0 - PANEL.0) / 2.0;
    (x.min(screen.0 - PANEL.0 - GAP).max(GAP), y.max(0.0))
}

/// Makes this app's menus and file dialogs dark whatever Windows uses.
///
/// Windows only offers this through two unnamed functions, which Explorer itself uses. If a future
/// version drops them, the menus follow its light style again.
pub fn use_dark_menus() {
    unsafe {
        let Ok(library) = LoadLibraryW(w!("uxtheme.dll")) else { return };
        let function = |ordinal: usize| GetProcAddress(library, PCSTR(ordinal as *const u8));
        let (Some(set_mode), Some(refresh)) = (function(135), function(136)) else { return };
        const FORCE_DARK: i32 = 2;
        let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set_mode);
        let refresh: unsafe extern "system" fn() = std::mem::transmute(refresh);
        set_mode(FORCE_DARK);
        refresh();
    }
}

impl App {
    pub fn open_menu(&mut self) {
        self.leave_picker();
        self.finish_animations(); // the menu blocks the frame loop while it is open
        // Nothing useful can be done when a menu cannot be built.
        let Ok(choice) = self.show_menu() else { return };
        match choice {
            QUIT => unsafe { PostQuitMessage(0) },
            LOCATION => self.edit_place(),
            PIN => {
                self.settings.pinned = !self.settings.pinned;
                self.settings.save();
                self.apply_pin();
            }
            CARDS => self.arrange_cards(),
            AUTOSTART => {
                let on = !settings::autostart(settings::AUTOSTART);
                if settings::set_autostart(settings::AUTOSTART, on).is_err() {
                    self.warn("Can't change this setting", "Windows didn't allow it.");
                }
            }
            NOTIFICATIONS => {
                self.settings.notifications = !self.settings.notifications;
                self.settings.save();
            }
            NOTIFY_ALWAYS => {
                self.settings.notify_always = !self.settings.notify_always;
                self.settings.save();
            }
            WIRELESS_MOUSE => {
                self.settings.wireless_mouse = !self.settings.wireless_mouse;
                self.settings.save();
                self.state.lock().unwrap().watch_mouse(self.settings.wireless_mouse);
            }
            CLOCK_THEME => self.set_clock(ClockBackground::Theme),
            CLOCK_COLOR => {
                let start = if let ClockBackground::Color(c) = self.settings.clock { c } else { 0x2563EB };
                self.pick_color(Target::Clock, start, false);
            }
            CLOCK_IMAGE => {
                if let Ok(path) = self.ask_image() {
                    self.set_clock(ClockBackground::Image(path));
                }
            }
            MONITOR.. => {
                if let Some(monitor) = self.monitors.get(choice - MONITOR) {
                    self.settings.monitor = monitor.name.clone();
                    self.settings.position = None; // back to top centre
                    self.settings.save();
                }
            }
            THEME_SOLID => self.pick_color(Target::Solid, self.settings.solid, false),
            THEME_GRADIENT => {
                self.set_theme(Theme::Gradient);
                self.editing = Some(View::Gradient);
            }
            THEME_WALLPAPER => match wallpaper::colors(self.monitor()) {
                Some(columns) => {
                    self.settings.wallpaper = against_wallpaper(&columns);
                    self.set_theme(Theme::Wallpaper);
                }
                None => self.warn("Can't read the desktop's colors", "Your theme is unchanged."),
            },
            _ => {}
        }
        self.shown = None; // repaint
    }

    /// Returns the chosen command, or 0.
    fn show_menu(&self) -> Result<usize> {
        let check = |on: bool| if on { MF_STRING | MF_CHECKED } else { MF_STRING };
        unsafe {
            let menu = CreatePopupMenu()?;
            let themes = CreatePopupMenu()?;
            let theme = self.settings.theme;
            AppendMenuW(themes, check(theme == Theme::Solid), THEME_SOLID, w!("Solid color..."))?;
            AppendMenuW(themes, check(theme == Theme::Gradient), THEME_GRADIENT, w!("Gradient..."))?;
            AppendMenuW(themes, check(theme == Theme::Wallpaper), THEME_WALLPAPER, w!("Follow wallpaper"))?;
            AppendMenuW(menu, MF_POPUP, themes.0 as usize, w!("Theme"))?;

            let clock = CreatePopupMenu()?;
            let now = &self.settings.clock;
            AppendMenuW(clock, check(*now == ClockBackground::Theme), CLOCK_THEME, w!("Match theme"))?;
            AppendMenuW(clock, check(matches!(now, ClockBackground::Color(_))), CLOCK_COLOR, w!("Pick a color..."))?;
            AppendMenuW(clock, check(matches!(now, ClockBackground::Image(_))), CLOCK_IMAGE, w!("Pick an image..."))?;
            AppendMenuW(menu, MF_POPUP, clock.0 as usize, w!("Clock background"))?;

            let monitors = CreatePopupMenu()?;
            for (i, m) in self.monitors.iter().enumerate() {
                let main = if m.main { ", main" } else { "" };
                let text = format!("Monitor {} ({} x {}{main})", i + 1, m.right - m.left, m.bottom - m.top);
                AppendMenuW(monitors, check(m == self.monitor()), MONITOR + i, &HSTRING::from(text))?;
            }
            AppendMenuW(menu, MF_POPUP, monitors.0 as usize, w!("Switch monitor"))?;
            AppendMenuW(menu, MF_STRING, CARDS, w!("Arrange cards..."))?;
            AppendMenuW(menu, MF_STRING, LOCATION, w!("Weather location..."))?;

            let notices = CreatePopupMenu()?;
            let on = self.settings.notifications;
            AppendMenuW(notices, check(on), NOTIFICATIONS, w!("Show on the island"))?;
            let quiet = check(self.settings.notify_always) | if on { MF_ENABLED } else { MF_GRAYED };
            AppendMenuW(notices, quiet, NOTIFY_ALWAYS, w!("Also during Do Not Disturb"))?;
            AppendMenuW(menu, MF_POPUP, notices.0 as usize, w!("Notifications"))?;
            AppendMenuW(menu, check(self.settings.pinned), PIN, w!("Pin on top"))?;
            AppendMenuW(menu, check(self.settings.wireless_mouse), WIRELESS_MOUSE, w!("Wireless mouse"))?;
            AppendMenuW(menu, check(settings::autostart(settings::AUTOSTART)), AUTOSTART, w!("Start with Windows"))?;
            AppendMenuW(menu, MF_SEPARATOR, 0, None)?;
            AppendMenuW(menu, MF_STRING, QUIT, w!("Quit"))?;

            let mut p = POINT::default();
            GetCursorPos(&mut p)?;
            let _ = SetForegroundWindow(self.window); // lets a click elsewhere close the menu
            let choice = TrackPopupMenu(menu, TPM_RETURNCMD, p.x, p.y, 0, self.window, None).0;
            let _ = DestroyMenu(menu); // also destroys the submenus
            Ok(choice as usize)
        }
    }

    fn set_theme(&mut self, theme: Theme) {
        self.settings.theme = theme;
        self.settings.save();
    }

    /// Shown by the island itself, like any other notification.
    fn warn(&mut self, title: &str, body: &str) {
        let (title, body) = (title.into(), body.into());
        self.notices.push_back(Toast::Notice { app: "Windyisle".into(), title, body, quiet: false, id: String::new() });
    }

    pub fn change_color(&mut self, index: usize) {
        if let Some(&color) = self.settings.gradient.get(index) {
            self.pick_color(Target::Gradient(index), color, false);
        }
    }

    /// Adds a colour after `index`, starting from the one the gradient already shows there.
    pub fn add_color(&mut self, index: usize) {
        let Some(&[from, to]) = self.settings.gradient.get(index..index + 2) else { return };
        let before = self.settings.clone();
        let between = to_rgb(mix(rgb(from), rgb(to), 0.5));
        self.settings.gradient.insert(index + 1, between);
        self.pick_color(Target::Gradient(index + 1), between, true);
        match &mut self.picking {
            Some(picking) => picking.before = before,
            None => self.settings = before,
        }
    }

    /// Opens the picker; the chosen colour shows on the island at once.
    fn pick_color(&mut self, target: Target, color: u32, touched: bool) {
        let m = self.monitor();
        let position = self.settings.position.filter(|_| m.name == self.settings.monitor);
        // The island's size while this is being picked: see `choose_view`.
        let size = if target == Target::Solid { (200.0, PILL_HEIGHT) } else { CARD };
        let (x, y) = picker_corner(pill_corner(position, size, m.size()), size, m.size());
        let (x, y) = (m.left + (x * m.scale).round() as i32, m.top + (y * m.scale).round() as i32);
        // Without a picker nothing changes; creating a window only fails when Windows is out of resources.
        if let Ok(picker) = Picker::open(self.window, color, touched, x, y, m.scale) {
            self.picking = Some(Picking { picker, target, before: self.settings.clone() });
        }
    }

    pub fn step_picker(&mut self) {
        let Some(picking) = &mut self.picking else { return };
        let finished = picking.picker.step();
        let color = picking.picker.color();
        let changed = match picking.target {
            Target::Solid => {
                self.settings.theme = Theme::Solid;
                std::mem::replace(&mut self.settings.solid, color) != color
            }
            Target::Clock => {
                let new = ClockBackground::Color(color);
                std::mem::replace(&mut self.settings.clock, new.clone()) != new
            }
            Target::Gradient(i) => std::mem::replace(&mut self.settings.gradient[i], color) != color,
        };
        if changed {
            self.shown = None; // repaint
        }
        if let Some(keep) = finished {
            self.close_picker(keep);
        }
    }

    pub fn close_picker(&mut self, keep: bool) {
        let Some(Picking { before, .. }) = self.picking.take() else { return };
        if keep {
            self.settings.save();
        } else {
            // Only the colours: the island may have been moved in the meantime.
            (self.settings.theme, self.settings.solid) = (before.theme, before.solid);
            (self.settings.gradient, self.settings.clock) = (before.gradient, before.clock);
        }
        self.shown = None;
    }

    /// A click anywhere else keeps a colour that was changed.
    pub fn leave_picker(&mut self) {
        if let Some(picking) = &self.picking {
            let keep = picking.picker.touched();
            self.close_picker(keep);
        }
    }

    fn set_clock(&mut self, background: ClockBackground) {
        let old = std::mem::replace(&mut self.settings.clock, background);
        if !self.load_clock_picture() {
            self.settings.clock = old;
            self.load_clock_picture();
            return self.warn("Can't open this image", "Try a JPG or PNG file.");
        }
        self.settings.save();
    }

    fn ask_image(&self) -> Result<String> {
        unsafe {
            let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)?;
            dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
                pszName: w!("Images"),
                pszSpec: w!("*.jpg;*.jpeg;*.png;*.bmp;*.gif;*.webp"),
            }])?;
            dialog.Show(self.window)?; // cancelling is an error
            let raw = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let path = raw.to_string().unwrap_or_default();
            CoTaskMemFree(Some(raw.0 as _));
            Ok(path)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_stays_on_the_monitor() {
        let screen = (1920.0, 1080.0);
        assert_eq!(picker_corner((770.0, 8.0), CARD, screen), (830.0, 208.0)); // centred below
        let (x, y) = picker_corner((1540.0, 892.0), CARD, screen); // no room below: above
        assert_eq!((x, y + PANEL.1 + 12.0), (1600.0, 892.0));
        assert_eq!(picker_corner((0.0, 0.0), (200.0, PILL_HEIGHT), screen), (12.0, 46.0));
    }
}
