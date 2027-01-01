//! User choices, kept in HKCU\Software\Windyisle.
use crate::Tab;
use crate::theme::MAX_COLORS;
use crate::weather::Place;
use std::path::{Path, PathBuf};

const KEY: &str = r"Software\Windyisle";

#[derive(Clone, Debug, Default, PartialEq)]
pub enum ClockBackground {
    #[default]
    Theme,
    /// 0xRRGGBB
    Color(u32),
    /// Full path of an image
    Image(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Theme {
    #[default]
    Solid,
    Gradient,
    Wallpaper,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub theme: Theme,
    // Each theme keeps its colours (0xRRGGBB) while another one is in use.
    pub solid: u32,
    /// 2 to MAX_COLORS colours from left to right
    pub gradient: Vec<u32>,
    /// What "Follow wallpaper" found when it was last clicked
    pub wallpaper: Vec<u32>,
    /// Device name such as `\\.\DISPLAY1`; empty means the main display.
    pub monitor: String,
    /// Centre and top of the resting pill, in DIPs from the monitor's corner. None is top centre.
    pub position: Option<(f32, f32)>,
    pub clock: ClockBackground,
    pub place: Option<Place>,
    /// Show a wireless mouse's battery
    pub wireless_mouse: bool,
    /// Stay above other windows
    pub pinned: bool,
    pub notifications: bool,
    /// Show them even while Windows is in Do Not Disturb
    pub notify_always: bool,
    /// The cards to show, in scroll order; never empty
    pub cards: Vec<Tab>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::Solid,
            solid: 0x08080A,
            gradient: vec![0x4338CA, 0xBE185D],
            wallpaper: Vec::new(),
            monitor: String::new(),
            position: None,
            clock: ClockBackground::Theme,
            place: None,
            wireless_mouse: false,
            pinned: true,
            notifications: true,
            notify_always: true,
            cards: CARDS.map(|c| c.0).to_vec(),
        }
    }
}

impl Settings {
    pub fn colors(&self) -> &[u32] {
        match self.theme {
            Theme::Gradient => &self.gradient,
            Theme::Wallpaper if !self.wallpaper.is_empty() => &self.wallpaper,
            _ => std::slice::from_ref(&self.solid),
        }
    }

    pub fn load() -> Self {
        let key = windows_registry::CURRENT_USER.open(KEY);
        let standard = Self::default();
        let text = |name: &str| key.as_ref().ok().and_then(|k| k.get_string(name).ok()).unwrap_or_default();
        Self {
            theme: match text("Theme").as_str() {
                "gradient" => Theme::Gradient,
                "wallpaper" => Theme::Wallpaper,
                _ => Theme::Solid,
            },
            solid: parse_colors(&text("SolidColor")).first().copied().unwrap_or(standard.solid),
            gradient: Some(parse_colors(&text("GradientColors"))).filter(|c| c.len() >= 2).unwrap_or(standard.gradient),
            wallpaper: parse_colors(&text("WallpaperColors")),
            monitor: text("Monitor"),
            position: parse_position(&text("Position")),
            clock: parse_clock(&text("ClockBackground")),
            place: parse_place(&text("Place")),
            wireless_mouse: text("WirelessMouse") == "on",
            pinned: text("PinOnTop") != "off",
            notifications: text("Notifications") != "off",
            notify_always: text("NotifyInDoNotDisturb") != "off",
            cards: cards_from(&text("Cards"), &text("HiddenCards")),
        }
    }

    pub fn save(&self) {
        let position = self.position.map_or(String::new(), |(x, y)| format!("{x},{y}"));
        let place = self.place.as_ref().map_or(String::new(), |p| format!("{},{},{}", p.latitude, p.longitude, p.name));
        let clock = match &self.clock {
            ClockBackground::Theme => String::new(),
            ClockBackground::Color(c) => format!("#{c:06x}"),
            ClockBackground::Image(path) => path.clone(),
        };
        let theme = match self.theme {
            Theme::Solid => "solid",
            Theme::Gradient => "gradient",
            Theme::Wallpaper => "wallpaper",
        };
        let (solid, gradient, wallpaper) = (hex(&[self.solid]), hex(&self.gradient), hex(&self.wallpaper));
        let name = |tab: &Tab| CARDS.iter().find(|c| c.0 == *tab).unwrap().1;
        let cards = self.cards.iter().map(name).collect::<Vec<_>>().join(" ");
        let hidden = CARDS.iter().filter(|c| !self.cards.contains(&c.0)).map(|c| c.1).collect::<Vec<_>>().join(" ");
        let switch = |on: bool| if on { "on" } else { "off" }.to_string();
        // A failed write only means the choice is forgotten at the next start.
        if let Ok(key) = windows_registry::CURRENT_USER.create(KEY) {
            for (name, value) in [
                ("Theme", &theme.to_string()), ("SolidColor", &solid), ("GradientColors", &gradient),
                ("WallpaperColors", &wallpaper), ("Monitor", &self.monitor), ("Position", &position),
                ("ClockBackground", &clock), ("Place", &place),
                ("WirelessMouse", &switch(self.wireless_mouse)), ("PinOnTop", &switch(self.pinned)),
                ("Notifications", &switch(self.notifications)), ("NotifyInDoNotDisturb", &switch(self.notify_always)),
                ("Cards", &cards), ("HiddenCards", &hidden),
            ] {
                let _ = key.set_string(name, value);
            }
        }
    }
}

/// Every card in its standard order, with the name it is stored under.
pub const CARDS: [(Tab, &str); 7] = [
    (Tab::Media, "song"), (Tab::Clock, "clock"), (Tab::Timer, "timer"), (Tab::Calendar, "calendar"),
    (Tab::Weather, "weather"), (Tab::Mixer, "mixer"), (Tab::System, "system"),
];

/// The stored cards, plus any that did not exist yet when they were stored.
fn cards_from(shown: &str, hidden: &str) -> Vec<Tab> {
    let (mut cards, hidden_cards) = (parse_cards(shown), parse_cards(hidden));
    if cards.is_empty() {
        return CARDS.map(|c| c.0).to_vec();
    }
    for (tab, _) in CARDS {
        // Versions before the timer card stored no list of hidden ones, so there only the timer is new.
        let new = if hidden.is_empty() { tab == Tab::Timer } else { !hidden_cards.contains(&tab) };
        if new && !cards.contains(&tab) {
            cards.push(tab);
        }
    }
    cards
}

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where Task Manager notes the programs that were switched off there; their first byte is odd
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
pub const AUTOSTART: &str = "Windyisle";

/// Whether Windows starts the program registered as `name`.
pub fn autostart(name: &str) -> bool {
    let user = windows_registry::CURRENT_USER;
    let switched_off = user.open(APPROVED).and_then(|k| k.get_value(name)).is_ok_and(|v| v.first().is_some_and(|b| b & 1 == 1));
    user.open(RUN).is_ok_and(|k| k.get_string(name).is_ok()) && !switched_off
}

pub fn set_autostart(name: &str, on: bool) -> std::io::Result<()> {
    let user = windows_registry::CURRENT_USER;
    let key = user.create(RUN)?;
    if !on {
        return Ok(key.remove_value(name)?);
    }
    let program = startup_program()?; // first, so that a failed copy changes nothing
    if let Ok(approved) = user.create(APPROVED) {
        let _ = approved.remove_value(name); // usually there is none
    }
    Ok(key.set_string(name, format!("\"{}\"", program.display()).as_str())?)
}

/// The version of the copy in %LOCALAPPDATA%\Windyisle, stored under `KEY`
const KEPT_VERSION: &str = "KeptVersion";

/// What Windows should start: this exe where it is, except under `npx`, which runs it from npm's cache.
/// Clearing that cache must not break the startup entry, so that one gets a copy of its own.
fn startup_program() -> std::io::Result<PathBuf> {
    let program = std::env::current_exe()?;
    let local = std::env::var_os("LOCALAPPDATA").ok_or(std::io::ErrorKind::NotFound)?;
    let kept = Path::new(&local).join("Windyisle").join("windyisle.exe");
    let key = windows_registry::CURRENT_USER.create(KEY)?;
    let mine = env!("CARGO_PKG_VERSION");
    if program == kept {
        key.set_string(KEPT_VERSION, mine)?; // someone may have put a newer exe here by hand
        return Ok(program);
    }
    if !from_npx(&program) {
        return Ok(program);
    }
    if keep_copy(&program, &kept, mine, &key.get_string(KEPT_VERSION).unwrap_or_default())? {
        key.set_string(KEPT_VERSION, mine)?;
    }
    Ok(kept)
}

/// Whether the path is inside npx's cache: `...\_npx\<hash>\node_modules\...`
fn from_npx(program: &Path) -> bool {
    let parts: Vec<_> = program.components().map(|c| c.as_os_str()).collect();
    parts.windows(3).any(|w| w[0].eq_ignore_ascii_case("_npx") && w[2].eq_ignore_ascii_case("node_modules"))
}

/// Puts `program`, of version `mine`, at `kept`, unless a newer one is there. True if `kept` is now this program.
/// A copy that cannot be replaced (it is running) stays as it is until a later start.
fn keep_copy(program: &Path, kept: &Path, mine: &str, theirs: &str) -> std::io::Result<bool> {
    let number = |v: &str| v.split('.').map(|n| n.parse().unwrap_or(0)).collect::<Vec<u32>>();
    if kept.exists() && number(theirs) > number(mine) {
        return Ok(false);
    }
    let bytes = std::fs::read(program)?;
    if std::fs::read(kept).is_ok_and(|old| old == bytes) {
        return Ok(true);
    }
    if let Some(folder) = kept.parent() {
        std::fs::create_dir_all(folder)?;
    }
    // Written beside it and then renamed, so that a half-written exe is never the one Windows starts.
    let new = kept.with_extension("new");
    match std::fs::write(&new, bytes).and_then(|()| std::fs::rename(&new, kept)) {
        Ok(()) => Ok(true),
        Err(error) => {
            let _ = std::fs::remove_file(&new);
            if kept.exists() { Ok(false) } else { Err(error) }
        }
    }
}

/// Windows starts the copy that ran last (see `startup_program` for npx), so moving the exe or getting a newer one needs no extra step.
pub fn refresh_autostart() {
    if autostart(AUTOSTART) {
        let _ = set_autostart(AUTOSTART, true);
    }
}

fn parse_cards(s: &str) -> Vec<Tab> {
    let mut cards = Vec::new();
    for word in s.split_whitespace() {
        if let Some((tab, _)) = CARDS.iter().find(|c| c.1 == word)
            && !cards.contains(tab)
        {
            cards.push(*tab);
        }
    }
    cards
}

fn hex(colors: &[u32]) -> String {
    colors.iter().map(|c| format!("#{c:06x}")).collect::<Vec<_>>().join(" ")
}

fn parse_colors(s: &str) -> Vec<u32> {
    let color = |c: &str| u32::from_str_radix(c.strip_prefix('#')?, 16).ok().filter(|c| *c <= 0xFFFFFF);
    s.split_whitespace().filter_map(color).take(MAX_COLORS).collect()
}

fn parse_position(s: &str) -> Option<(f32, f32)> {
    let (x, y) = s.split_once(',')?;
    let (x, y): (f32, f32) = (x.parse().ok()?, y.parse().ok()?);
    (x.is_finite() && y.is_finite()).then_some((x, y))
}

fn parse_clock(s: &str) -> ClockBackground {
    match s.strip_prefix('#') {
        Some(hex) => u32::from_str_radix(hex, 16).map_or(ClockBackground::Theme, |c| ClockBackground::Color(c & 0xFFFFFF)),
        None if s.is_empty() => ClockBackground::Theme,
        None => ClockBackground::Image(s.to_string()),
    }
}

fn parse_place(s: &str) -> Option<Place> {
    let mut parts = s.splitn(3, ',');
    let (latitude, longitude) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    Some(Place { latitude, longitude, name: parts.next()?.to_string() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_text_parses_and_bad_text_falls_back() {
        assert_eq!(parse_position("12.5,0"), Some((12.5, 0.0)));
        assert_eq!(parse_position("NaN,0"), None);
        assert_eq!(parse_colors("#ff0000 #00ff00 junk #1234567"), [0xFF0000, 0x00FF00]);
        assert_eq!(parse_colors(&hex(&[0x0A0B0C, 0xFFFFFF])), [0x0A0B0C, 0xFFFFFF]);
        assert_eq!(parse_colors("Obsidian"), []); // what older versions stored
        assert_eq!(parse_cards("system song junk system"), [Tab::System, Tab::Media]);
        let all = CARDS.map(|c| c.0);
        assert_eq!(cards_from("", ""), all);
        assert_eq!(cards_from("system song", ""), [Tab::System, Tab::Media, Tab::Timer], "from before the timer card");
        assert_eq!(cards_from("song system", "clock timer calendar weather mixer"), [Tab::Media, Tab::System]);
        assert_eq!(parse_clock("#00ff80"), ClockBackground::Color(0x00FF80));
        assert_eq!(parse_clock("#nope"), ClockBackground::Theme);
        assert_eq!(parse_clock(r"C:\a.png"), ClockBackground::Image(r"C:\a.png".into()));
        let athens = Place { name: "Athens, Attica, Greece".into(), latitude: 37.98, longitude: 23.73 };
        assert_eq!(parse_place("37.98,23.73,Athens, Attica, Greece"), Some(athens));
        assert_eq!(parse_place(""), None);
    }

    #[test]
    fn only_npx_runs_need_a_copy() {
        let npx = r"C:\Users\a\AppData\Local\npm-cache\_npx\1a2b3c\node_modules\windyisle\bin\windyisle.exe";
        assert!(from_npx(Path::new(npx)));
        assert!(from_npx(Path::new(r"D:\cache\_NPX\1a2b3c\Node_Modules\windyisle\bin\windyisle.exe")), "moved cache");
        for stays in [
            r"C:\Users\a\Downloads\windyisle.exe",
            r"C:\Users\a\AppData\Roaming\npm\node_modules\windyisle\bin\windyisle.exe",
            r"C:\Users\a\AppData\Local\Windyisle\windyisle.exe",
            r"C:\code\_npx\windyisle.exe",
        ] {
            assert!(!from_npx(Path::new(stays)), "{stays}");
        }
    }

    #[test]
    fn kept_copy_is_updated_but_not_downgraded() {
        use std::os::windows::fs::OpenOptionsExt;
        let folder = std::env::temp_dir().join(format!("windyisle-keep-{}", std::process::id()));
        let (program, kept) = (folder.join("new.exe"), folder.join("kept").join("windyisle.exe"));
        std::fs::create_dir_all(&folder).unwrap();
        let run = |content: &str, mine, theirs| {
            std::fs::write(&program, content).unwrap();
            let current = keep_copy(&program, &kept, mine, theirs).unwrap();
            (current, std::fs::read_to_string(&kept).unwrap())
        };
        assert_eq!(run("one", "1.0.0", "9.0.0"), (true, "one".into()), "no copy yet, whatever the registry says");
        assert_eq!(run("two", "1.10.0", "1.9.0"), (true, "two".into()));
        assert_eq!(run("old", "1.9.0", "1.10.0"), (false, "two".into()));
        assert_eq!(run("same version", "1.10.0", "1.10.0"), (true, "same version".into()));
        // Held open without sharing, as good as running: it cannot be replaced.
        let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(&kept).unwrap();
        assert_eq!(run("three", "2.0.0", "1.10.0"), (false, "same version".into()));
        assert!(!kept.with_extension("new").exists());
        drop(held);
        assert_eq!(run("three", "2.0.0", "1.10.0"), (true, "three".into()));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn autostart_can_be_switched() {
        const NAME: &str = "windyisle-test";
        assert!(!autostart(NAME));
        set_autostart(NAME, true).unwrap();
        assert!(autostart(NAME));
        // Switched off in Task Manager, then on again here.
        let approved = windows_registry::CURRENT_USER.create(APPROVED).unwrap();
        approved.set_bytes(NAME, windows_registry::Type::Bytes, &[3, 0, 0, 0]).unwrap();
        assert!(!autostart(NAME));
        set_autostart(NAME, true).unwrap();
        assert!(autostart(NAME));
        set_autostart(NAME, false).unwrap();
        assert!(!autostart(NAME));
    }
}
