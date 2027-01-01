//! User choices, kept in HKCU\Software\Windyisle.
use crate::Tab;
use crate::theme::MAX_COLORS;
use crate::weather::Place;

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

pub fn set_autostart(name: &str, on: bool) -> windows_registry::Result<()> {
    let user = windows_registry::CURRENT_USER;
    let key = user.create(RUN)?;
    if !on {
        return key.remove_value(name);
    }
    if let Ok(approved) = user.create(APPROVED) {
        let _ = approved.remove_value(name); // usually there is none
    }
    let program = std::env::current_exe().unwrap_or_default();
    key.set_string(name, format!("\"{}\"", program.display()).as_str())
}

/// Windows starts the copy that ran last, so moving the exe or getting a newer one needs no extra step.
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
