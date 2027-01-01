#![windows_subsystem = "windows"]

mod call;
mod cards;
mod draw;
mod menu;
mod mice;
mod mixer;
mod picker;
mod settings;
mod sources;
mod theme;
mod timer;
mod wallpaper;
mod weather;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::mem::discriminant;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Globalization::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_FILENAME};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{IShellItem, SHCreateItemFromParsingName, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result, w};

use draw::*;
use menu::{Picking, Target};
use mixer::MixerCommand;
use settings::{ClockBackground, Settings};
use sources::*;
use theme::Look;
use timer::Timer;
use weather::{Place, WeatherCommand};

// Everything is in DIPs at 100% scaling.
const SURFACE: (f32, f32) = (420.0, 216.0);
const CARD: (f32, f32) = (380.0, 188.0);
const PILL_HEIGHT: f32 = 34.0;
const TOP: f32 = 8.0;
const MAX_RADIUS: f32 = 30.0;
const HOVER_DELAY: Duration = Duration::from_millis(120);
const STATUS_TIME: Duration = Duration::from_millis(1800);
const NOTICE_TIME: Duration = Duration::from_secs(5);
const TIME_UP_TIME: Duration = Duration::from_secs(60);
/// How long a notification stays after the pointer leaves it
const LINGER_TIME: Duration = Duration::from_secs(2);
const SEARCH_DELAY: Duration = Duration::from_millis(350);
/// How long a paused song stays the first card.
const PAUSED_TIME: Duration = Duration::from_secs(60);
const VIEW_FADE: f32 = 0.38;
const SONG_FADE: f32 = 0.6;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tab {
    Media,
    Clock,
    Timer,
    Calendar,
    Weather,
    Mixer,
    System,
    /// Only there during a call, and then always first
    Call,
}

#[derive(Clone, PartialEq)]
enum View {
    Clock,
    Playing,
    Open(Tab),
    Toast(Toast),
    /// The gradient editor
    Gradient,
    /// Where cards are moved, hidden and brought back
    Arrange,
}

impl View {
    fn is_notice(&self) -> bool {
        matches!(self, View::Toast(Toast::Notice { .. } | Toast::TimeUp(_)))
    }

    /// Whether moving between the two needs a cross-fade; a changed volume level does not.
    fn same_kind(&self, other: &View) -> bool {
        match (self, other) {
            (View::Toast(a), View::Toast(b)) => discriminant(a) == discriminant(b),
            _ => self == other,
        }
    }
}

#[derive(Clone, Copy)]
enum Hit {
    Previous,
    Toggle,
    Next,
    Seek(f64),
    /// Puts the player at this place in the list on the song card
    Player(usize),
    Tab(Tab),
    EditPlace,
    Place(usize),
    Swatch(usize),
    AddColor(usize),
    RemoveColor(usize),
    Done,
    /// Volume slider and mute button of the app at this place in the list
    Level(usize),
    Mute(usize),
    MoreApps,
    Tile(Tab),
    ToggleCard(Tab),
    /// Opens or closes the list of sound outputs
    Outputs,
    Output(usize),
    Timer(timer::Action),
    OpenNotice,
    DismissNotice,
    MuteMicrophone,
    OpenCall,
}

enum Input {
    Press,
    /// Physical pixels from the surface's corner
    Click(f32, f32),
    Released,
    Wheel(i32),
    Menu,
    Clipboard,
    Character(char),
    Blur,
}

thread_local! {
    static INPUT: RefCell<Vec<Input>> = const { RefCell::new(Vec::new()) };
}

/// Slightly underdamped spring: a soft start and a barely visible overshoot.
#[derive(Clone, Copy)]
struct Spring {
    value: f32,
    velocity: f32,
}

impl Spring {
    fn step(&mut self, target: f32, dt: f32) {
        const STIFFNESS: f32 = 210.0;
        const DAMPING: f32 = 24.0;
        // Fixed substeps keep the motion stable when a frame is late.
        for _ in 0..8 {
            let dt = dt / 8.0;
            self.velocity += ((target - self.value) * STIFFNESS - self.velocity * DAMPING) * dt;
            self.value += self.velocity * dt;
        }
        if (target - self.value).abs() < 0.1 && self.velocity.abs() < 2.0 {
            *self = Spring { value: target, velocity: 0.0 };
        }
    }
}

/// A value that cross-fades to its replacement.
struct Fading<T> {
    now: T,
    before: T,
    /// 0 when a change starts, 1 when it is over
    t: f32,
}

impl<T: Clone + PartialEq> Fading<T> {
    fn new(value: T) -> Self {
        Self { before: value.clone(), now: value, t: 1.0 }
    }

    /// Returns true while fading.
    fn step(&mut self, value: &T, dt: f32, seconds: f32) -> bool {
        if *value != self.now {
            self.before = std::mem::replace(&mut self.now, value.clone());
            self.t = 0.0;
        }
        self.t = (self.t + dt / seconds).min(1.0);
        self.t < 1.0
    }
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[derive(Clone, PartialEq)]
struct Monitor {
    name: String,
    /// Physical pixels
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    scale: f32,
    main: bool,
}

impl Monitor {
    /// Size in DIPs
    fn size(&self) -> (f32, f32) {
        ((self.right - self.left) as f32 / self.scale, (self.bottom - self.top) as f32 / self.scale)
    }
}

struct Drag {
    start: POINT,
    /// Pointer relative to the pill's top centre, in DIPs
    grab: (f32, f32),
    moving: bool,
}

/// The weather card's city search while it has the keyboard.
#[derive(Default)]
struct Search {
    query: String,
    typed: Option<Instant>,
}

struct App {
    window: HWND,
    canvas: Canvas,
    state: State,
    media_commands: Sender<MediaCommand>,
    weather_commands: Sender<WeatherCommand>,
    mixer_commands: Sender<MixerCommand>,
    settings: Settings,
    monitors: Vec<Monitor>,
    monitors_read: Instant,
    width: Spring,
    height: Spring,
    view: View,
    leaving: View,
    view_time: f32,
    /// Direction of travel between cards: -1, 0 or 1
    slide: f32,
    tab: Tab,
    look: Look,
    album: Option<(Arc<Image>, Look)>,
    clock_picture: Option<Arc<Image>>,
    /// Title and artist
    song: Fading<(String, String)>,
    cover: Fading<Option<Arc<Image>>>,
    progress: f32,
    /// Held progress bar, and the song's length
    seeking: Option<(Rect, f64)>,
    /// Where the last drag ended; shown until the player has caught up
    sought: Option<(f32, Instant)>,
    /// 1 while the progress bar is a full wave, 0 when it is straight
    wave: f32,
    wave_phase: f32,
    bars: [f32; BANDS],
    hits: Vec<(Rect, Hit)>,
    /// Index in `hits` of the control under the pointer.
    hot: Option<usize>,
    hover_since: Option<Instant>,
    /// After closing a notification, until the pointer has left
    ignore_hover: bool,
    cursor: (f32, f32),
    drag: Option<Drag>,
    search: Option<Search>,
    /// The open editor: `View::Gradient` or `View::Arrange`
    editing: Option<View>,
    /// App whose volume slider is held, and where the slider is
    sliding: Option<(String, Rect)>,
    /// Whether the mixer and the call card are on screen
    watching: (bool, bool),
    mixer_page: usize,
    choosing_output: bool,
    timer: Timer,
    /// Times on screen when they were last drawn
    timer_text: (String, Option<String>),
    /// Card being moved, and how far from its left edge it is held
    moving_card: Option<(Tab, f32)>,
    /// Left edge of each card's tile in the editor
    tiles: [f32; 7],
    picking: Option<Picking>,
    last_playing: Option<Instant>,
    status: Option<(Toast, Instant)>,
    notices: VecDeque<Toast>,
    notice_until: Option<Instant>,
    locks: [bool; 2],
    shown: Option<(Shared, SYSTEMTIME)>,
    hidden: bool,
}

impl App {
    fn new(
        window: HWND, state: State, media_commands: Sender<MediaCommand>,
        weather_commands: Sender<WeatherCommand>, mixer_commands: Sender<MixerCommand>, settings: Settings,
    ) -> Result<Self> {
        let mut app = Self {
            window,
            canvas: Canvas::new()?,
            state,
            media_commands,
            weather_commands,
            mixer_commands,
            look: Look::gradient(settings.colors()),
            settings,
            monitors: list_monitors(),
            monitors_read: Instant::now(),
            width: Spring { value: PILL_HEIGHT, velocity: 0.0 },
            height: Spring { value: PILL_HEIGHT, velocity: 0.0 },
            view: View::Clock,
            leaving: View::Clock,
            view_time: 1.0,
            slide: 0.0,
            tab: Tab::Clock,
            album: None,
            clock_picture: None,
            song: Fading::new(Default::default()),
            cover: Fading::new(None),
            progress: 0.0,
            seeking: None,
            sought: None,
            wave: 0.0,
            wave_phase: 0.0,
            bars: [0.0; BANDS],
            hits: Vec::new(),
            hot: None,
            hover_since: None,
            ignore_hover: false,
            cursor: (0.0, 0.0),
            drag: None,
            search: None,
            editing: None,
            sliding: None,
            watching: (false, false),
            mixer_page: 0,
            choosing_output: false,
            timer: Timer::default(),
            timer_text: Default::default(),
            moving_card: None,
            tiles: [0.0; 7],
            picking: None,
            last_playing: None,
            status: None,
            notices: VecDeque::new(),
            notice_until: None,
            locks: [lock_state(VK_CAPITAL), lock_state(VK_NUMLOCK)],
            shown: None,
            hidden: false,
        };
        app.load_clock_picture();
        app.apply_pin();
        Ok(app)
    }

    fn pill(&self) -> Rect {
        Rect::new((SURFACE.0 - self.width.value) / 2.0, TOP, self.width.value, self.height.value)
    }

    /// The chosen monitor, or the main one when it is unplugged or none was chosen.
    fn monitor(&self) -> &Monitor {
        let chosen = self.monitors.iter().find(|m| m.name == self.settings.monitor);
        chosen.or(self.monitors.iter().find(|m| m.main)).unwrap_or(&self.monitors[0])
    }

    /// Where the surface's corner goes, in physical pixels, so the pill stays on the monitor.
    fn origin(&self) -> POINT {
        let m = self.monitor();
        let position = self.settings.position.filter(|_| m.name == self.settings.monitor);
        let (x, y) = pill_corner(position, (self.width.value, self.height.value), m.size());
        POINT {
            x: m.left + ((x - (SURFACE.0 - self.width.value) / 2.0) * m.scale).round() as i32,
            y: m.top + ((y - TOP) * m.scale).round() as i32,
        }
    }

    fn apply_pin(&self) {
        let level = if self.settings.pinned { HWND_TOPMOST } else { HWND_NOTOPMOST };
        let _ = unsafe { SetWindowPos(self.window, level, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
    }

    /// The chosen cards in scroll order. The song card needs a song.
    fn tabs(&self, shared: &Shared) -> Vec<Tab> {
        let tabs: Vec<Tab> =
            self.settings.cards.iter().copied().filter(|t| *t != Tab::Media || shared.media.is_some()).collect();
        let tabs = if tabs.is_empty() { vec![Tab::Clock] } else { tabs };
        shared.call.iter().map(|_| Tab::Call).chain(tabs).collect()
    }

    fn arrange_cards(&mut self) {
        for (i, tab) in self.arrangement().into_iter().enumerate() {
            self.tiles[tab as usize] = tile_x(i);
        }
        self.editing = Some(View::Arrange);
    }

    /// Every card as the editor shows them: the chosen ones first, then the hidden ones.
    fn arrangement(&self) -> Vec<Tab> {
        let hidden = settings::CARDS.iter().map(|c| c.0).filter(|t| !self.settings.cards.contains(t));
        self.settings.cards.iter().copied().chain(hidden).collect()
    }

    /// Moves the tiles to their places and the held one to the pointer. Returns true while they move.
    fn step_tiles(&mut self, dt: f32) -> bool {
        if let Some((tab, grab)) = self.moving_card {
            let last = self.settings.cards.len() - 1;
            let x = (self.cursor.0 - grab).clamp(tile_x(0), tile_x(last));
            self.tiles[tab as usize] = x;
            move_card(&mut self.settings.cards, tab, ((x - tile_x(0)) / TILE_PITCH).round() as usize);
        }
        let mut moving = self.moving_card.is_some();
        for (i, tab) in self.arrangement().into_iter().enumerate() {
            let x = &mut self.tiles[tab as usize];
            if self.moving_card.is_some_and(|m| m.0 == tab) || *x == tile_x(i) {
                continue;
            }
            *x += (tile_x(i) - *x) * (1.0 - (-16.0 * dt).exp());
            if (tile_x(i) - *x).abs() < 0.3 {
                *x = tile_x(i);
            }
            moving = true;
        }
        moving
    }

    /// Where the pointer is on a slider with this grab area, 0 to 1.
    fn slider_value(&self, r: Rect) -> f32 {
        ((self.cursor.0 - r.x - cards::GRAB_EDGE) / (r.w - 2.0 * cards::GRAB_EDGE)).clamp(0.0, 1.0)
    }

    fn follow_seek(&mut self) {
        if let Some((r, _)) = self.seeking {
            self.progress = self.slider_value(r);
        }
    }

    /// Moves the progress bar: with the pointer while it is held, otherwise with the song.
    fn step_progress(&mut self, media: &Media, dt: f32) -> bool {
        self.follow_seek();
        self.sought = self.sought.filter(|s| s.1.elapsed() < Duration::from_secs(1));
        let goal = match self.sought {
            _ if self.seeking.is_some() => self.progress,
            Some((progress, _)) => progress,
            None if media.duration > 0.0 => (media.position / media.duration) as f32,
            None => 0.0,
        };
        self.progress += (goal - self.progress) * (1.0 - (-8.0 * dt).exp());

        let height = if media.playing && self.seeking.is_none() { 1.0 } else { 0.0 };
        self.wave += (height - self.wave) * (1.0 - (-9.0 * dt).exp());
        if (height - self.wave).abs() < 0.01 {
            self.wave = height;
        }
        self.wave_phase = (self.wave_phase + 14.0 * dt) % cards::WAVELENGTH;
        let visible = self.view == View::Open(Tab::Media);
        (goal - self.progress).abs() > 0.004 || visible && (self.wave > 0.0 || self.seeking.is_some())
    }

    /// Sets the held slider's app to where the pointer is.
    fn step_slider(&mut self, shared: &mut Shared) {
        let Some((id, r)) = &self.sliding else { return };
        let level = self.slider_value(*r);
        let Some(app) = shared.apps.iter_mut().flatten().find(|a| a.id == *id) else { return };
        if (app.level, app.muted) != (level, false) {
            let _ = self.mixer_commands.send(MixerCommand::Level(id.clone(), level));
            // Show it at once; the mixer thread reports back a little later.
            (app.level, app.muted) = (level, false);
            self.state.lock().unwrap().apps = shared.apps.clone();
        }
    }

    fn run(&mut self) {
        let mut last = Instant::now();
        loop {
            let mut message = MSG::default();
            let mut dirty = false;
            while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                if message.message == WM_QUIT {
                    return;
                }
                dirty |= message.message != WM_MOUSEMOVE;
                unsafe {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            let dt = last.elapsed().as_secs_f32().min(0.05);
            last = Instant::now();

            let busy = self.frame(dt, dirty);
            if busy && unsafe { DwmFlush() }.is_ok() {
                continue;
            }
            let playing = !self.hidden && matches!(&self.shown, Some((s, _)) if s.media.as_ref().is_some_and(|m| m.playing));
            let wait = if busy { 16 } else if playing { 33 } else if self.hover_since.is_some() { 30 } else { 100 };
            unsafe { MsgWaitForMultipleObjects(None, false, wait, QS_ALLINPUT) };
        }
    }

    /// Advances and, if anything changed, repaints. Returns true while an animation is running.
    fn frame(&mut self, dt: f32, dirty: bool) -> bool {
        if self.monitors_read.elapsed() > Duration::from_secs(1) {
            self.monitors_read = Instant::now();
            let monitors = list_monitors();
            if !monitors.is_empty() && monitors != self.monitors {
                self.monitors = monitors;
                self.shown = None;
            }
        }
        let mut shared = {
            let mut s = self.state.lock().unwrap();
            let copy = s.clone();
            s.toasts.clear();
            copy
        };
        self.collect_toasts(std::mem::take(&mut shared.toasts));

        let hidden = self.search.is_none() && self.editing.is_none() && self.picking.is_none() && fullscreen_app(self.monitor());
        if hidden != self.hidden {
            self.hidden = hidden;
            let _ = unsafe { ShowWindow(self.window, if hidden { SW_HIDE } else { SW_SHOWNOACTIVATE }) };
        }

        let mut pointer = POINT::default();
        let _ = unsafe { GetCursorPos(&mut pointer) };
        self.move_drag(pointer, dt);
        let (origin, scale) = (self.origin(), self.monitor().scale);
        self.cursor = ((pointer.x - origin.x) as f32 / scale, (pointer.y - origin.y) as f32 / scale);
        // Another window may cover an island that is not pinned.
        let reachable = self.settings.pinned || unsafe { WindowFromPoint(pointer) } == self.window;
        let inside = !hidden && reachable && self.pill().contains(self.cursor.0, self.cursor.1);
        self.ignore_hover &= inside;
        self.hover_since = if inside && !self.ignore_hover { self.hover_since.or(Some(Instant::now())) } else { None };

        for input in INPUT.take() {
            self.handle(input, pointer, &shared);
        }
        self.step_picker();
        self.step_slider(&mut shared);
        if let Some(search) = &mut self.search
            && search.typed.is_some_and(|t| t.elapsed() > SEARCH_DELAY)
        {
            search.typed = None;
            let _ = self.weather_commands.send(WeatherCommand::Search(search.query.clone()));
        }
        let time = Instant::now();
        if self.timer.finished(time) {
            self.notices.push_front(Toast::TimeUp(self.timer.minutes));
            self.notice_until = None;
            play_alarm(true);
        }
        if hidden {
            return false;
        }

        let view = self.choose_view(&shared);
        let changed = view != self.view;
        if !view.same_kind(&self.view) {
            let tabs = self.tabs(&shared);
            let place = |tab: &Tab| tabs.iter().position(|t| t == tab).unwrap_or(0) as i32;
            self.slide = match (&self.view, &view) {
                (View::Open(from), View::Open(to)) => (place(to) - place(from)).signum() as f32,
                _ => 0.0,
            };
            self.leaving = self.view.clone();
            self.view_time = 0.0;
        }
        self.view = view;
        let song_open = self.view == View::Open(Tab::Media);
        if song_open != shared.song_open {
            self.state.lock().unwrap().song_open = song_open;
        }
        let watching = (self.view == View::Open(Tab::Mixer), self.view == View::Open(Tab::Call));
        if watching != self.watching {
            self.choosing_output = false;
            self.watching = watching;
            let _ = self.mixer_commands.send(MixerCommand::Watch { apps: watching.0 || watching.1, microphone: watching.1 });
        }

        let mut now = unsafe { GetLocalTime() };
        (now.wSecond, now.wMilliseconds) = (0, 0); // the clock shows minutes
        let (w, h) = self.view_size(&self.view, &shared, &now);
        self.width.step(w, dt);
        self.height.step(h, dt);
        self.view_time = (self.view_time + dt / VIEW_FADE).min(1.0);
        let goal = self.target_look(&shared);
        let mut busy = self.look.approach(&goal, 1.0 - (-7.0 * dt).exp());
        busy |= self.width.value != w || self.height.value != h || self.view_time < 1.0;
        busy |= self.drag.as_ref().is_some_and(|d| d.moving);
        busy |= self.view == View::Arrange && self.step_tiles(dt);
        if let Some(media) = &shared.media {
            busy |= self.song.step(&(media.title.clone(), media.artist.clone()), dt, SONG_FADE);
            busy |= self.cover.step(&media.art, dt, SONG_FADE);
            busy |= self.step_progress(media, dt);
        }
        for (bar, band) in self.bars.iter_mut().zip(shared.bands) {
            let speed = if band > *bar { 30.0 } else { 9.0 };
            *bar += (band - *bar) * (speed * dt).min(1.0);
            if *bar < 0.005 {
                *bar = 0.0;
            }
        }

        let bars_moving = self.bars.iter().any(|&b| b > 0.0);
        let shown = Some((shared, now));
        let hot = self.hits.iter().position(|(r, _)| r.contains(self.cursor.0, self.cursor.1));
        let hot_changed = hot != self.hot;
        let timer_text = match self.view {
            View::Open(Tab::Timer) => (self.timer.text(time), None),
            View::Clock | View::Playing => (String::new(), self.timer.pill(time)),
            _ => Default::default(),
        };
        let ticked = timer_text != self.timer_text;
        self.timer_text = timer_text;
        self.hot = hot;
        if dirty || busy || changed || bars_moving || hot_changed || ticked || shown != self.shown {
            self.shown = shown;
            let (shared, now) = self.shown.clone().unwrap();
            // A failed frame (for example while the display is switching) is redrawn next time.
            if self.paint(&shared, &now).is_err() {
                self.shown = None;
            }
        }
        busy
    }

    fn view_size(&self, view: &View, shared: &Shared, now: &SYSTEMTIME) -> (f32, f32) {
        match view {
            View::Clock | View::Playing => (self.resting_width(view, shared, now), PILL_HEIGHT),
            View::Open(_) | View::Gradient | View::Arrange => CARD,
            View::Toast(Toast::Notice { .. } | Toast::TimeUp(_)) => (380.0, 76.0),
            View::Toast(Toast::Copied(_)) => (300.0, 40.0),
            View::Toast(Toast::Lock { .. }) => (210.0, 40.0),
            View::Toast(_) => (270.0, 40.0),
        }
    }

    fn finish_animations(&mut self) {
        let Some((shared, now)) = self.shown.clone() else { return };
        let (w, h) = self.view_size(&self.view, &shared, &now);
        self.width = Spring { value: w, velocity: 0.0 };
        self.height = Spring { value: h, velocity: 0.0 };
        (self.view_time, self.song.t, self.cover.t) = (1.0, 1.0, 1.0);
        self.look = self.target_look(&shared);
        let _ = self.paint(&shared, &now);
    }

    fn move_drag(&mut self, pointer: POINT, dt: f32) {
        let Some(drag) = &mut self.drag else { return };
        if !drag.moving {
            let distance = (pointer.x - drag.start.x).abs().max((pointer.y - drag.start.y).abs());
            drag.moving = distance as f32 > 6.0 * self.monitors.iter().map(|m| m.scale).fold(1.0, f32::max);
            if !drag.moving {
                return;
            }
        }
        // A card shrinks to the pill while it moves, so bring the pill's centre under the pointer.
        let ease = 1.0 - (-14.0 * dt).exp();
        drag.grab.0 -= drag.grab.0 * ease;
        drag.grab.1 += (PILL_HEIGHT / 2.0 - drag.grab.1) * ease;
        let grab = drag.grab;
        let over = |m: &&Monitor| {
            (m.left..m.right).contains(&pointer.x) && (m.top..m.bottom).contains(&pointer.y)
        };
        let m = self.monitors.iter().find(over).unwrap_or(self.monitor()).clone();
        let (w, h) = m.size();
        let x = (pointer.x - m.left) as f32 / m.scale - grab.0;
        let y = (pointer.y - m.top) as f32 / m.scale - grab.1;
        let half = self.width.value / 2.0;
        self.settings.position = Some((x.clamp(half, w - half), y.clamp(0.0, h - PILL_HEIGHT)));
        self.settings.monitor = m.name;
    }

    fn target_look(&mut self, shared: &Shared) -> Look {
        let theme = Look::gradient(self.settings.colors());
        match (&self.view, &self.settings.clock) {
            (View::Playing | View::Open(Tab::Media), _) => {
                let Some(art) = shared.media.as_ref().and_then(|m| m.art.as_ref()) else { return theme };
                if self.album.as_ref().is_none_or(|a| !Arc::ptr_eq(&a.0, art)) {
                    self.album = Some((art.clone(), Look::album(&art.pixels)));
                }
                self.album.as_ref().unwrap().1
            }
            (View::Open(Tab::Clock), ClockBackground::Color(color)) => Look::solid(*color),
            // Pictures are dimmed, so they always carry white text.
            (View::Open(Tab::Clock), ClockBackground::Image(_)) if self.clock_picture.is_some() => Look::solid(0x08080A),
            _ => theme,
        }
    }

    fn collect_toasts(&mut self, mut new: Vec<Toast>) {
        for (i, (key, name)) in [(VK_CAPITAL, "Caps Lock"), (VK_NUMLOCK, "Num Lock")].into_iter().enumerate() {
            let on = lock_state(key);
            if on != self.locks[i] {
                self.locks[i] = on;
                new.push(Toast::Lock { name, on });
            }
        }
        for toast in new {
            if let Toast::Notice { quiet, .. } = toast {
                if !self.settings.notifications || quiet && !self.settings.notify_always {
                    continue;
                }
                self.notices.push_back(toast);
                if self.notices.len() > 5 {
                    self.notices.remove(1); // drop the oldest one that is not on screen
                }
            } else {
                self.status = Some((toast, Instant::now() + STATUS_TIME));
            }
        }
    }

    fn choose_view(&mut self, shared: &Shared) -> View {
        let now = Instant::now();
        let playing = shared.media.as_ref().is_some_and(|m| m.playing);
        if playing {
            self.last_playing = Some(now);
        }
        let resting = if playing { View::Playing } else { View::Clock };
        if self.search.is_some() {
            return View::Open(Tab::Weather);
        }
        if self.seeking.is_some() && shared.media.is_some() {
            return View::Open(Tab::Media);
        }
        if self.sliding.is_some() {
            return View::Open(self.tab); // the pointer may leave the card while it holds a slider
        }
        if self.drag.as_ref().is_some_and(|d| d.moving) {
            return resting;
        }
        match self.picking.as_ref().map(|p| p.target) {
            Some(Target::Solid) => return View::Clock,
            Some(Target::Clock) => return View::Open(Tab::Clock),
            _ => {}
        }
        if let Some(editor) = &self.editing {
            return editor.clone();
        }
        if self.status.as_ref().is_some_and(|s| now > s.1) {
            self.status = None;
        }
        let reading = self.view.is_notice();
        if reading && self.hover_since.is_some() {
            self.notice_until = self.notice_until.map(|until| until.max(now + LINGER_TIME));
        }
        if self.notice_until.is_some_and(|until| now > until) {
            self.notice_until = None;
            self.notices.pop_front();
        }
        if self.hover_since.is_some_and(|since| since.elapsed() >= HOVER_DELAY) && !reading {
            let tabs = self.tabs(shared);
            if !tabs.contains(&self.tab) {
                self.tab = tabs[0];
            }
            return View::Open(self.tab);
        }
        if let Some((toast, _)) = &self.status {
            return View::Toast(toast.clone());
        }
        if let Some(notice) = self.notices.front() {
            let time = if matches!(notice, Toast::TimeUp(_)) { TIME_UP_TIME } else { NOTICE_TIME };
            self.notice_until.get_or_insert(now + time);
            return View::Toast(notice.clone());
        }
        // The next hover starts on the first card, but not on a song that stopped a while ago.
        if self.hover_since.is_none() {
            let recent = self.last_playing.is_some_and(|t| t.elapsed() < PAUSED_TIME);
            let tabs = self.tabs(shared);
            self.tab = *tabs.iter().find(|t| **t != Tab::Media || recent).unwrap_or(&tabs[0]);
        }
        resting
    }

    fn handle(&mut self, input: Input, pointer: POINT, shared: &Shared) {
        match input {
            Input::Press => {
                self.leave_picker();
                unsafe {
                    SetCapture(self.window);
                    if !self.settings.pinned {
                        let _ = SetWindowPos(self.window, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                    }
                }
                let hit = self.hits.iter().find(|(r, _)| r.contains(self.cursor.0, self.cursor.1)).copied();
                match hit {
                    Some((r, Hit::Level(i))) => {
                        let app = shared.apps.iter().flatten().nth(i);
                        return self.sliding = app.map(|a| (a.id.clone(), r));
                    }
                    Some((r, Hit::Seek(duration))) => {
                        self.seeking = Some((r, duration));
                        return self.follow_seek(); // a quick click is let go before the next frame
                    }
                    Some((r, Hit::Tile(tab))) if self.settings.cards.contains(&tab) => {
                        return self.moving_card = Some((tab, self.cursor.0 - r.x));
                    }
                    _ => {}
                }
                let grab = (self.cursor.0 - SURFACE.0 / 2.0, self.cursor.1 - TOP);
                self.drag = Some(Drag { start: pointer, grab, moving: false });
            }
            Input::Released => {
                self.sliding = None;
                if let Some((_, duration)) = self.seeking.take() {
                    self.sought = Some((self.progress, Instant::now()));
                    let _ = self.media_commands.send(MediaCommand::Seek(self.progress as f64 * duration));
                }
                if self.moving_card.take().is_some() {
                    self.settings.save();
                }
                if self.drag.take().is_some_and(|d| d.moving) {
                    self.hover_since = None;
                    self.settings.save();
                }
            }
            Input::Click(x, y) => {
                if self.drag.as_ref().is_some_and(|d| d.moving) {
                    return;
                }
                let scale = self.monitor().scale;
                let (x, y) = (x / scale, y / scale);
                let Some((_, hit)) = self.hits.iter().find(|(r, _)| r.contains(x, y)).copied() else { return };
                let command = match hit {
                    Hit::Previous => MediaCommand::Previous,
                    Hit::Toggle => MediaCommand::Toggle,
                    Hit::Player(i) => match shared.players.get(i) {
                        Some(player) => MediaCommand::Select(player.id.clone()),
                        None => return,
                    },
                    Hit::Next => MediaCommand::Next,
                    Hit::Seek(_) => return, // sent when it is let go
                    Hit::Tab(tab) => {
                        self.search = None;
                        return self.tab = tab;
                    }
                    Hit::EditPlace => return self.edit_place(),
                    Hit::Place(i) => return self.pick_place(i, shared),
                    Hit::Swatch(i) => return self.change_color(i),
                    Hit::AddColor(i) => return self.add_color(i),
                    Hit::RemoveColor(i) => {
                        // A cancelled picker may just have taken a colour away.
                        if (i < self.settings.gradient.len()) && self.settings.gradient.len() > 2 {
                            self.settings.gradient.remove(i);
                        }
                        return self.settings.save();
                    }
                    Hit::Done => return self.editing = None,
                    Hit::Level(_) => return, // handled while it is held
                    Hit::Mute(i) => {
                        if let Some(app) = shared.apps.iter().flatten().nth(i) {
                            let _ = self.mixer_commands.send(MixerCommand::Mute(app.id.clone(), !app.muted));
                        }
                        return;
                    }
                    Hit::Outputs => {
                        self.choosing_output = !self.choosing_output;
                        return self.mixer_page = 0;
                    }
                    Hit::Output(i) => {
                        if let Some(output) = shared.outputs.get(i) {
                            let _ = self.mixer_commands.send(MixerCommand::Output(output.id.clone()));
                        }
                        self.choosing_output = false;
                        return self.mixer_page = 0;
                    }
                    Hit::Timer(action) => return self.timer.act(action, Instant::now()),
                    Hit::OpenNotice => {
                        if let Some(Toast::Notice { id, .. }) = self.close_notice() {
                            open_app(&id);
                        }
                        return;
                    }
                    Hit::DismissNotice => return drop(self.close_notice()),
                    Hit::MuteMicrophone => {
                        if let Some(call) = &shared.call {
                            let _ = self.mixer_commands.send(MixerCommand::MuteMicrophone(!call.muted));
                        }
                        return;
                    }
                    Hit::OpenCall => {
                        // Call apps run only once, so starting one again brings its window forward.
                        return shared.call.iter().for_each(|c| shell_open(&c.app));
                    }
                    Hit::MoreApps => return self.mixer_page += 1,
                    Hit::Tile(tab) if self.settings.cards.contains(&tab) => return,
                    Hit::Tile(tab) | Hit::ToggleCard(tab) => {
                        toggle_card(&mut self.settings.cards, tab);
                        return self.settings.save();
                    }
                };
                let _ = self.media_commands.send(command);
            }
            Input::Wheel(step) if self.search.is_none() => {
                let tabs = self.tabs(shared);
                let i = tabs.iter().position(|t| *t == self.tab).unwrap_or(0) as i32;
                self.tab = tabs[(i + step).rem_euclid(tabs.len() as i32) as usize];
            }
            Input::Wheel(_) => {}
            Input::Clipboard => {
                if let Some(text) = clipboard_text(self.window) {
                    self.status = Some((Toast::Copied(text), Instant::now() + STATUS_TIME));
                }
            }
            Input::Character(c) => {
                let Some(search) = &mut self.search else {
                    if c == '\u{1b}' {
                        self.editing = None;
                    }
                    return;
                };
                match c {
                    '\u{1b}' => return self.search = None,
                    '\r' => return self.pick_place(0, shared),
                    '\u{8}' => drop(search.query.pop()),
                    c if !c.is_control() && search.query.chars().count() < 60 => search.query.push(c),
                    _ => return,
                }
                search.typed = (search.query.trim().len() > 1).then(Instant::now);
            }
            Input::Blur => self.search = None,
            Input::Menu => self.open_menu(),
        }
    }

    fn close_notice(&mut self) -> Option<Toast> {
        self.notice_until = None;
        self.ignore_hover = true; // no card should open under the pointer right away
        let notice = self.notices.pop_front();
        if matches!(notice, Some(Toast::TimeUp(_))) {
            play_alarm(false);
        }
        notice
    }

    fn edit_place(&mut self) {
        self.editing = None;
        self.tab = Tab::Weather;
        self.search = Some(Search::default());
        unsafe {
            let _ = SetForegroundWindow(self.window);
            let _ = SetFocus(self.window);
        }
    }

    fn pick_place(&mut self, index: usize, shared: &Shared) {
        let Some(place) = self.found_places(shared).and_then(|p| p.get(index)).cloned() else { return };
        let _ = self.weather_commands.send(WeatherCommand::Show(place.clone()));
        self.settings.place = Some(place);
        self.settings.save();
        self.search = None;
    }

    /// Results, but only once they belong to what is typed now.
    fn found_places<'a>(&self, shared: &'a Shared) -> Option<&'a Vec<Place>> {
        let found = shared.found.as_ref()?;
        (found.query == self.search.as_ref()?.query).then_some(found.places.as_ref()?)
    }

    fn load_clock_picture(&mut self) -> bool {
        self.clock_picture = None;
        if let ClockBackground::Image(path) = &self.settings.clock {
            // Twice the card's size keeps it sharp at 200% scaling.
            let picture = load_picture(path, CARD.0 as u32 * 2, CARD.1 as u32 * 2);
            self.clock_picture = picture.ok().map(Arc::new);
            return self.clock_picture.is_some();
        }
        true
    }

    fn paint(&mut self, shared: &Shared, now: &SYSTEMTIME) -> Result<()> {
        let (origin, scale) = (self.origin(), self.monitor().scale);
        let px = |dips: f32| (dips * scale).round() as i32;
        self.canvas.begin(px(SURFACE.0), px(SURFACE.1), scale)?;

        let pill = self.pill();
        let radius = (pill.h / 2.0).min(MAX_RADIUS);
        self.canvas.opacity = 1.0;
        let look = self.look;
        self.canvas.background(pill, radius, &look)?;

        self.canvas.clip(pill);
        const TRAVEL: f32 = 36.0;
        const GONE: f32 = 0.42;
        if self.view_time < GONE {
            self.canvas.opacity = 1.0 - smooth(self.view_time / GONE);
            self.canvas.shift(-self.slide * TRAVEL * smooth(self.view_time));
            let leaving = self.leaving.clone();
            self.paint_view(&leaving, pill, shared, now);
        }
        self.hits.clear(); // only the arriving view can be clicked
        let arriving = smooth((self.view_time - 0.28) / 0.72);
        self.canvas.opacity = arriving;
        self.canvas.shift(self.slide * TRAVEL * (1.0 - smooth(self.view_time)));
        let view = self.view.clone();
        self.paint_view(&view, pill, shared, now);
        self.canvas.shift(0.0);
        if let View::Open(tab) = view {
            // Between two cards the dots stay put.
            self.canvas.opacity = if self.slide == 0.0 { arriving } else { 1.0 };
            self.paint_tabs(Rect::new((SURFACE.0 - CARD.0) / 2.0, TOP, CARD.0, CARD.1), tab, shared);
        }
        self.canvas.opacity = 1.0;
        self.canvas.unclip();

        let edge = Rect::new(pill.x + 0.5, pill.y + 0.5, pill.w - 1.0, pill.h - 1.0);
        self.canvas.outline(edge, radius, theme::Paint::Ink(0.12));
        self.canvas.present(self.window, origin.x, origin.y)
    }
}

const TILE_PITCH: f32 = 49.5;

/// Left edge of a place in the card editor.
fn tile_x(place: usize) -> f32 {
    (SURFACE.0 - CARD.0) / 2.0 + 18.5 + place as f32 * TILE_PITCH
}

fn move_card(cards: &mut Vec<Tab>, tab: Tab, to: usize) {
    if let Some(from) = cards.iter().position(|t| *t == tab) {
        cards.remove(from);
        cards.insert(to.min(cards.len()), tab);
    }
}

/// Hides a card, or brings it back at the end. The last one stays.
fn toggle_card(cards: &mut Vec<Tab>, tab: Tab) {
    match cards.iter().position(|t| *t == tab) {
        Some(i) if cards.len() > 1 => drop(cards.remove(i)),
        Some(_) => {}
        None => cards.push(tab),
    }
}

/// Top-left corner for a pill of `size`, kept inside a `screen` of that many DIPs.
fn pill_corner(position: Option<(f32, f32)>, size: (f32, f32), screen: (f32, f32)) -> (f32, f32) {
    let (center, top) = position.unwrap_or((screen.0 / 2.0, TOP));
    (
        (center - size.0 / 2.0).min(screen.0 - size.0).max(0.0),
        top.min(screen.1 - size.1).max(0.0),
    )
}

// ---------- helpers ----------

/// Windows' own alarm sound, a few seconds long.
fn play_alarm(on: bool) {
    let file = on.then(|| HSTRING::from(format!(r"{}\Media\Alarm01.wav", std::env::var("SystemRoot").unwrap_or_default())));
    let sound = file.as_ref().map_or(PCWSTR::null(), |f| PCWSTR(f.as_ptr()));
    let _ = unsafe { PlaySoundW(sound, None, SND_FILENAME | SND_ASYNC) }; // null stops it
}

/// Brings up the app that sent a notification. Windows does not tell which chat or page it was about.
fn open_app(id: &str) {
    if let Some(app) = app_link(id) {
        shell_open(&app);
    }
}

fn shell_open(path: &str) {
    unsafe { ShellExecuteW(None, None, &HSTRING::from(path), None, None, SW_SHOWNORMAL) };
}

/// Where Windows keeps the app called `id`. Parts of an app can have ids of their own that cannot be opened.
fn app_link(id: &str) -> Option<String> {
    let family = id.split_once('!').map_or(String::new(), |(family, _)| format!("{family}!App"));
    [id.to_string(), family].into_iter().filter(|id| !id.is_empty()).map(|id| format!(r"shell:AppsFolder\{id}")).find(|link| {
        unsafe { SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(link.as_str()), None) }.is_ok()
    })
}

fn percent_text(value: f32) -> String {
    format!("{:.0}%", value * 100.0)
}

fn duration_text(seconds: f64) -> String {
    let s = seconds as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

fn days_in_month(year: u16, month: u16) -> u16 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Empty cells before day 1. Weekdays count from Sunday = 0; `first` is the week's first day.
fn month_offset(weekday: u16, day: u16, first: u16) -> u16 {
    (weekday + 35 - (day - 1) + 7 - first) % 7
}

fn first_weekday() -> u16 {
    let mut text = [0u16; 2];
    unsafe { GetLocaleInfoEx(PCWSTR::null(), LOCALE_IFIRSTDAYOFWEEK, Some(&mut text)) };
    (text[0].wrapping_sub(b'0' as u16).min(6) + 1) % 7 // Windows counts from Monday = 0
}

fn time_text(t: &SYSTEMTIME) -> String {
    let mut buffer = [0u16; 32];
    let n = unsafe { GetTimeFormatEx(PCWSTR::null(), TIME_NOSECONDS, Some(t), None, Some(&mut buffer)) };
    String::from_utf16_lossy(&buffer[..(n as usize).saturating_sub(1)])
}

fn date_text(t: &SYSTEMTIME, format: PCWSTR) -> String {
    let mut buffer = [0u16; 64];
    let n = unsafe {
        GetDateFormatEx(PCWSTR::null(), ENUM_DATE_FORMATS_FLAGS(0), Some(t), format, Some(&mut buffer), None)
    };
    String::from_utf16_lossy(&buffer[..(n as usize).saturating_sub(1)])
}

fn lock_state(key: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(key.0 as i32) & 1 != 0 }
}

fn list_monitors() -> Vec<Monitor> {
    unsafe extern "system" fn add(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        unsafe {
            let list = &mut *(list.0 as *mut Vec<Monitor>);
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            if GetMonitorInfoW(monitor, &mut info as *mut _ as *mut MONITORINFO).as_bool() {
                let (mut x, mut y) = (96, 96);
                let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y);
                let r = info.monitorInfo.rcMonitor;
                let end = info.szDevice.iter().position(|&c| c == 0).unwrap_or(info.szDevice.len());
                list.push(Monitor {
                    name: String::from_utf16_lossy(&info.szDevice[..end]),
                    left: r.left,
                    top: r.top,
                    right: r.right,
                    bottom: r.bottom,
                    scale: x as f32 / 96.0,
                    main: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
                });
            }
            TRUE
        }
    }
    let mut list: Vec<Monitor> = Vec::new();
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(add), LPARAM(&mut list as *mut _ as isize)) };
    list.sort_by(|a, b| a.name.cmp(&b.name));
    list
}

/// True when a borderless window (game, video, presentation) covers the island's monitor.
fn fullscreen_app(monitor: &Monitor) -> bool {
    unsafe {
        let window = GetForegroundWindow();
        let mut class = [0u16; 64];
        let n = GetClassNameW(window, &mut class) as usize;
        let class = String::from_utf16_lossy(&class[..n]);
        // The desktop and the Alt+Tab / Task View surfaces also cover the screen.
        if matches!(class.as_str(), "" | "Progman" | "WorkerW" | "XamlExplorerHostIslandWindow") {
            return false;
        }
        if GetWindowLongW(window, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0 {
            return false;
        }
        let mut r = RECT::default();
        let _ = GetWindowRect(window, &mut r);
        r.left <= monitor.left && r.top <= monitor.top && r.right >= monitor.right && r.bottom >= monitor.bottom
    }
}

/// First line of copied text, unless the source app (such as a password manager) marked it private.
fn clipboard_text(window: HWND) -> Option<String> {
    unsafe {
        OpenClipboard(window).ok()?;
        let read = || {
            let private = RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing"));
            if IsClipboardFormatAvailable(private).is_ok() {
                return None;
            }
            let history = RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory"));
            if clipboard_bytes(history).is_some_and(|b| b.iter().all(|&b| b == 0)) {
                return None;
            }
            let utf16: Vec<u16> = clipboard_bytes(CF_UNICODETEXT.0 as u32)?
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .take_while(|&c| c != 0)
                .collect();
            let text = String::from_utf16_lossy(&utf16);
            Some(text.trim().lines().next()?.to_string())
        };
        let text = read();
        let _ = CloseClipboard();
        text
    }
}

/// Up to 1 KB of one clipboard format. The clipboard must be open.
unsafe fn clipboard_bytes(format: u32) -> Option<Vec<u8>> {
    unsafe {
        let memory = HGLOBAL(GetClipboardData(format).ok()?.0);
        let data = GlobalLock(memory) as *const u8;
        if data.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(data, GlobalSize(memory).min(1024)).to_vec();
        let _ = GlobalUnlock(memory);
        Some(bytes)
    }
}

extern "system" fn window_proc(window: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let input = match message {
        WM_LBUTTONDOWN => Input::Press,
        WM_LBUTTONUP => {
            let click = Input::Click(lp.0 as i16 as f32, (lp.0 >> 16) as i16 as f32);
            INPUT.with_borrow_mut(|queue| queue.push(click));
            let _ = unsafe { ReleaseCapture() }; // sends WM_CAPTURECHANGED, so Released follows the click
            return LRESULT(0);
        }
        WM_CAPTURECHANGED => Input::Released,
        WM_KILLFOCUS => Input::Blur,
        WM_CHAR => match char::from_u32(wp.0 as u32) {
            Some(c) => Input::Character(c),
            None => return LRESULT(0), // half of a surrogate pair; no city needs one
        },
        WM_MOUSEWHEEL => Input::Wheel(if (wp.0 >> 16) as i16 > 0 { -1 } else { 1 }),
        WM_RBUTTONUP => Input::Menu,
        WM_CLIPBOARDUPDATE => Input::Clipboard,
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }
        _ => return unsafe { DefWindowProcW(window, message, wp, lp) },
    };
    INPUT.with_borrow_mut(|queue| queue.push(input));
    LRESULT(0)
}

fn main() -> Result<()> {
    unsafe {
        let _instance = CreateMutexW(None, false, w!("Local\\Windyisle"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Ok(());
        }
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?; // the file dialog needs this model
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
        menu::use_dark_menus();
        let module = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: module.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: w!("Windyisle"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let window = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.lpszClassName, w!("Windyisle"), WS_POPUP,
            0, 0, 0, 0, None, None, module, None,
        )?;
        AddClipboardFormatListener(window)?;
        let _ = ShowWindow(window, SW_SHOWNOACTIVATE);

        settings::refresh_autostart();
        let settings = Settings::load();
        let state = State::default();
        let (media_commands, media) = channel();
        let (weather_commands, weather) = channel();
        let (mixer_commands, mixer) = channel();
        state.lock().unwrap().watch_mouse(settings.wireless_mouse);
        sources::start(&state, media, weather, settings.place.clone(), mixer);
        App::new(window, state, media_commands, weather_commands, mixer_commands, settings)?.run();
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    #[test]
    fn spring_overshoots_slightly_then_settles() {
        for dt in [1.0 / 240.0, 1.0 / 60.0, 0.05] {
            let mut s = Spring { value: 100.0, velocity: 0.0 };
            let mut peak = 0.0f32;
            for _ in 0..(1.5 / dt) as usize {
                s.step(200.0, dt);
                peak = peak.max(s.value);
            }
            assert_eq!(s.value, 200.0, "dt {dt}");
            assert!(peak > 200.0 && peak < 203.0, "peak {peak}");
        }
    }

    #[test]
    fn calendar_layout() {
        assert_eq!((days_in_month(2024, 2), days_in_month(2100, 2), days_in_month(2000, 2)), (29, 28, 29));
        // 1 January 2027 is a Friday.
        assert_eq!(month_offset(5, 1, 1), 4); // Monday-first
        assert_eq!(month_offset(5, 1, 0), 5); // Sunday-first
        assert_eq!(month_offset(0, 31, 1), 4); // the 31st is a Sunday
    }

    #[test]
    fn pill_stays_on_the_monitor() {
        let screen = (1920.0, 1080.0);
        assert_eq!(pill_corner(None, (380.0, 188.0), screen), (770.0, TOP));
        assert_eq!(pill_corner(Some((1900.0, 1046.0)), (380.0, 188.0), screen), (1540.0, 892.0));
        assert_eq!(pill_corner(Some((10.0, 0.0)), (380.0, 188.0), screen), (0.0, 0.0));
    }

    #[test]
    fn dragging_moves_the_pill_and_follows_to_another_monitor() {
        let (media_commands, _) = channel();
        let (weather_commands, _) = channel();
        let mut app =
            App::new(HWND::default(), State::default(), media_commands, weather_commands, channel().0, Settings::default()).unwrap();
        let monitor = |name: &str, left, scale| Monitor {
            name: name.into(), left, top: 0, right: left + 1920, bottom: 1080, scale, main: left == 0,
        };
        app.monitors = vec![monitor("A", 0, 1.0), monitor("B", 1920, 1.5)];
        (app.width.value, app.height.value) = (176.0, PILL_HEIGHT);
        let center = |app: &App| app.origin().x as f32 + SURFACE.0 / 2.0 * app.monitor().scale;
        assert_eq!((center(&app), app.origin().y), (960.0, 0));

        // A small wobble is a click, not a drag.
        app.drag = Some(Drag { start: POINT { x: 960, y: 20 }, grab: (0.0, 12.0), moving: false });
        app.move_drag(POINT { x: 963, y: 22 }, 0.016);
        assert_eq!(app.settings.position, None);

        // Into the bottom corner: the pill touches the edges and an open card still fits.
        (0..90).for_each(|_| app.move_drag(POINT { x: 1919, y: 1079 }, 0.016));
        let (x, y) = app.settings.position.unwrap();
        assert_eq!((x, y), (1920.0 - 88.0, 1080.0 - PILL_HEIGHT));
        assert_eq!(pill_corner(Some((x, y)), CARD, (1920.0, 1080.0)), (1540.0, 892.0));

        // The second monitor has its own scaling; the pill stays centred on the pointer.
        (0..90).for_each(|_| app.move_drag(POINT { x: 2880, y: 600 }, 0.016));
        assert_eq!(app.settings.monitor, "B");
        assert!((center(&app) - 2880.0).abs() <= 1.0, "{}", center(&app));
        assert!((app.origin().y as f32 + (TOP + PILL_HEIGHT / 2.0) * 1.5 - 600.0).abs() <= 1.0);

        // An unplugged monitor sends the pill back to the main one's top centre.
        app.monitors.pop();
        assert_eq!((center(&app), app.origin().y), (960.0, 0));
    }

    #[test]
    fn cards_can_be_moved_and_hidden() {
        let mut cards = vec![Tab::Media, Tab::Clock, Tab::System];
        move_card(&mut cards, Tab::System, 0);
        assert_eq!(cards, [Tab::System, Tab::Media, Tab::Clock]);
        move_card(&mut cards, Tab::System, 9);
        assert_eq!(cards, [Tab::Media, Tab::Clock, Tab::System]);
        toggle_card(&mut cards, Tab::Clock);
        toggle_card(&mut cards, Tab::System);
        toggle_card(&mut cards, Tab::Media);
        assert_eq!(cards, [Tab::Media], "the last card stays");
        toggle_card(&mut cards, Tab::Clock);
        assert_eq!(cards, [Tab::Media, Tab::Clock]);
        assert!(tile_x(settings::CARDS.len() - 1) + TILE_PITCH <= (SURFACE.0 + CARD.0) / 2.0);
    }

    #[test]
    fn hover_opens_the_first_card() {
        let (commands, settings) = (channel().0, Settings { cards: vec![Tab::Media, Tab::System], ..Default::default() });
        let mut app = App::new(HWND::default(), State::default(), commands, channel().0, channel().0, settings).unwrap();
        let mut shared = Shared::default();
        app.choose_view(&shared);
        assert_eq!(app.tab, Tab::System);
        shared.media = Some(Media { playing: true, ..Default::default() });
        app.choose_view(&shared);
        assert_eq!(app.tab, Tab::Media);
        let call = call::Call { app: "".into(), name: "".into(), icon: None, microphone: "".into(), muted: false, muted_here: false };
        let in_call = Shared { call: Some(call), ..shared.clone() };
        app.choose_view(&in_call);
        assert_eq!((app.tab, app.tabs(&in_call)), (Tab::Call, vec![Tab::Call, Tab::Media, Tab::System]));
        app.settings.cards = vec![Tab::Media]; // and no song: still something to show
        shared.media = None;
        app.choose_view(&shared);
        assert_eq!(app.tab, Tab::Clock);
    }

    #[test]
    fn a_held_slider_sets_the_volume() {
        let (sender, commands) = channel();
        let mut app = App::new(HWND::default(), State::default(), channel().0, channel().0, sender, Settings::default()).unwrap();
        let volume = mixer::AppVolume { id: "a".into(), name: "A".into(), icon: None, level: 1.0, muted: true };
        let mut shared = Shared { apps: Some(vec![volume]), ..Default::default() };
        app.tab = Tab::Mixer;
        app.sliding = Some(("a".into(), Rect::new(100.0 - cards::GRAB_EDGE, 0.0, 200.0 + 2.0 * cards::GRAB_EDGE, 20.0)));
        app.cursor.0 = 150.0;
        app.step_slider(&mut shared);
        app.step_slider(&mut shared); // unmoved: nothing more to send
        app.cursor.0 = 900.0;
        app.step_slider(&mut shared);
        let sent: Vec<f32> = commands.try_iter().map(|c| if let MixerCommand::Level(_, l) = c { l } else { -1.0 }).collect();
        assert_eq!(sent, [0.25, 1.0]);
        assert!(!shared.apps.unwrap()[0].muted);
        assert!(app.choose_view(&Shared::default()) == View::Open(Tab::Mixer));
    }

    #[test]
    fn dragging_the_progress_dot_seeks_once() {
        let (sender, commands) = channel();
        let mut app = App::new(HWND::default(), State::default(), sender, channel().0, channel().0, Settings::default()).unwrap();
        let media = Media { playing: true, position: 20.0, duration: 200.0, ..Default::default() };
        let shared = Shared { media: Some(media.clone()), ..Default::default() };
        app.seeking = Some((Rect::new(100.0 - cards::GRAB_EDGE, 0.0, 200.0 + 2.0 * cards::GRAB_EDGE, 20.0), 200.0));
        app.cursor.0 = 130.0;
        app.step_progress(&media, 0.016);
        app.cursor.0 = 250.0;
        app.step_progress(&media, 0.016);
        assert_eq!(app.progress, 0.75);
        assert!(app.choose_view(&shared) == View::Open(Tab::Media), "stays open wherever the pointer goes");
        app.handle(Input::Released, POINT::default(), &shared);
        app.handle(Input::Released, POINT::default(), &shared);
        let sent: Vec<f64> = commands.try_iter().map(|c| if let MediaCommand::Seek(s) = c { s } else { -1.0 }).collect();
        assert_eq!(sent, [150.0]);
        app.step_progress(&media, 0.016); // the player still reports the old position
        assert_eq!(app.progress, 0.75);

        // A click: pressed and let go within one frame.
        app.hits = vec![(Rect::new(92.0, 0.0, 216.0, 20.0), Hit::Seek(200.0))];
        app.cursor = (150.0, 10.0);
        app.handle(Input::Press, POINT::default(), &shared);
        app.handle(Input::Click(150.0, 10.0), POINT::default(), &shared);
        app.handle(Input::Released, POINT::default(), &shared);
        assert!(matches!(commands.try_recv(), Ok(MediaCommand::Seek(s)) if s == 50.0));
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn notifications_wait_for_the_pointer_and_close() {
        let mut app = App::new(HWND::default(), State::default(), channel().0, channel().0, channel().0, Settings::default()).unwrap();
        let shared = Shared::default();
        let notice = |title: &str| Toast::Notice { app: "a".into(), title: title.into(), body: "".into(), quiet: false, id: "".into() };
        app.collect_toasts(vec![notice("first"), notice("second")]);
        app.view = app.choose_view(&shared);
        assert!(app.view == View::Toast(notice("first")));
        app.hover_since = Some(Instant::now() - HOVER_DELAY * 2); // pointing at it keeps it, even when its time is over
        app.notice_until = Some(Instant::now() - Duration::from_millis(1));
        assert!(app.choose_view(&shared) == View::Toast(notice("first")));
        app.close_notice();
        assert!(app.ignore_hover);
        app.hover_since = None;
        assert!(app.choose_view(&shared) == View::Toast(notice("second")));
        // A finished countdown goes first and stays a minute.
        app.notices.push_front(Toast::TimeUp(5));
        app.notice_until = None;
        assert!(app.choose_view(&shared) == View::Toast(Toast::TimeUp(5)));
        assert!(app.notice_until.unwrap() > Instant::now() + NOTICE_TIME * 2);
    }

    #[test]
    #[ignore = "looks up apps on this PC; opens nothing"]
    fn live_app_links() {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let phone = "Microsoft.YourPhone_8wekyb3d8bbwe";
        for id in [format!("{phone}!App"), format!("{phone}!YourPhoneNotifications_com.discord")] {
            assert_eq!(app_link(&id).unwrap(), format!(r"shell:AppsFolder\{phone}!App"));
        }
        assert!(app_link(r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe").is_some());
        assert_eq!((app_link(""), app_link("no such app")), (None, None));
    }

    #[test]
    fn notifications_follow_the_settings() {
        let mut app = App::new(HWND::default(), State::default(), channel().0, channel().0, channel().0, Settings::default()).unwrap();
        let notice = |quiet| vec![Toast::Notice { app: "a".into(), title: "b".into(), body: "c".into(), quiet, id: String::new() }];
        app.collect_toasts(notice(true));
        app.settings.notify_always = false;
        app.collect_toasts(notice(true));
        app.collect_toasts(notice(false));
        app.settings.notifications = false;
        app.collect_toasts(notice(false));
        assert_eq!(app.notices.len(), 2);
    }

    #[test]
    fn fading_restarts_only_on_change() {
        let mut f = Fading::new("a");
        assert!(!f.step(&"a", 0.1, 1.0));
        assert!(f.step(&"b", 0.1, 1.0));
        assert_eq!((f.before, f.now), ("a", "b"));
        assert!(!f.step(&"b", 1.0, 1.0));
    }

    #[test]
    fn cards_fit_the_surface() {
        // The spring overshoots by under 3%.
        assert!(CARD.0 * 1.03 <= SURFACE.0 && TOP + CARD.1 * 1.03 <= SURFACE.1);
    }

    /// Draws every view with sample data: cargo test render -- --ignored, then open cards.bmp.
    #[test]
    #[ignore = "writes cards.bmp to the temp folder for a visual check"]
    fn render_cards() {
        use crate::weather::{Day, Found, Weather};
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let cover = |a: [u8; 3], b: [u8; 3]| {
            let pixels = (0..64 * 64).flat_map(|i| { let c = if i % 64 + i / 64 < 70 { a } else { b }; [c[2], c[1], c[0], 255] });
            Some(Arc::new(Image { width: 64, height: 64, pixels: pixels.collect() }))
        };
        let media = Media {
            title: "A song with a rather long title that has to be cut".into(), artist: "The Artist".into(),
            playing: true, position: 73.0, duration: 211.0, art: cover([20, 90, 200], [240, 120, 40]),
        };
        let day = |d, code| Day { date: [2027, 1, d], code, high: 14.2, low: -3.4 };
        let weather = Weather {
            temperature: -12.4, feels: -18.0, wind: 32.0, code: 73, daytime: true,
            days: vec![day(1, 0), day(2, 2), day(3, 63), day(4, 73), day(5, 95)],
        };
        let place = |name: &str| Place { name: name.into(), latitude: 0.0, longitude: 0.0 };
        let volume = |name: &str, level, muted| mixer::AppVolume {
            id: name.into(), name: name.into(), icon: cover([20, 160, 90], [240, 240, 240]), level, muted,
        };
        let shared = Shared {
            outputs: [("Speakers (Realtek High Definition Audio)", false), ("Headphones (PD200X)", true), ("Monitor", false)]
                .map(|(name, current)| mixer::Output { id: name.into(), name: name.into(), current }).to_vec(),
            apps: Some(vec![
                volume("Discord", 1.0, false), volume("Google Chrome", 0.45, false), volume("Spotify", 0.7, true),
                volume("A game with a very long name", 0.0, false), volume("Steam", 0.3, false), volume("System sounds", 1.0, false),
            ]),
            media: Some(media), cpu: 0.42, gpu: 0.87, memory: 1.0, battery: Some((18, false)),
            download: 12.4e6, upload: 840e3, mouse: Some(mice::Battery { percent: 100, charging: false }),
            microphone: true, camera: true, weather: Some(weather),
            found: Some(Found { query: "athens".into(), places: Some(vec![place("Athens, Attica, Greece"), place("Athens, Georgia, United States")]) }),
            ..Default::default()
        };
        // August 2026 needs six rows in both Monday-first and Sunday-first calendars.
        let now = SYSTEMTIME { wYear: 2026, wMonth: 8, wDay: 31, wDayOfWeek: 1, wHour: 22, wMinute: 48, ..Default::default() };
        let (media_commands, _) = channel();
        let (weather_commands, _) = channel();
        let settings = Settings { place: Some(place("Llanfairpwllgwyngyll, Wales, United Kingdom")), ..Default::default() };
        let mut app = App::new(HWND::default(), State::default(), media_commands, weather_commands, channel().0, settings).unwrap();
        app.monitors.iter_mut().for_each(|m| m.scale = 1.0);
        app.bars = [0.9, 0.6, 0.8, 0.4, 0.2];
        app.progress = 0.35;
        app.wave = 1.0;
        app.song = Fading::new(("Song that is leaving".into(), "Old artist".into()));
        app.cover = Fading::new(cover([180, 20, 60], [30, 30, 30]));

        // A tall picture with a circle, which must stay round after cropping.
        let pixels: Vec<u8> = (0..300 * 500)
            .flat_map(|i: i32| {
                let (x, y) = (i % 300, i / 300);
                let circle = (x - 150).pow(2) + (y - 250).pow(2) < 60 * 60;
                if circle { [60, 200, 250, 255] } else { [200, (x / 2) as u8, 60, 255] }
            })
            .collect();
        let picture = save_bmp("island-picture.bmp", 300, 500, &pixels);

        app.arrange_cards();
        let notice = Toast::Notice { app: "Mail".into(), title: "New message".into(), body: "See you at eight".into(), quiet: false, id: "a".into() };
        let mut frames: Vec<(View, &str, ClockBackground, f32, f32)> = Vec::new();
        for theme in ["solid 08080A", "gradient FFFFFF 101014", "gradient FFB347 FF3CAC 2B86C5"] {
            for view in [
                View::Clock, View::Playing, View::Open(Tab::Media), View::Open(Tab::Clock), View::Open(Tab::Calendar),
                View::Open(Tab::Weather), View::Open(Tab::System), View::Toast(notice.clone()),
                View::Toast(Toast::Volume { level: 0.6, muted: false }),
            ] {
                frames.push((view, theme, ClockBackground::Theme, 1.0, 1.0));
            }
        }
        // A weather card that is nearly gone: nothing of it may stand out.
        frames.push((View::Open(Tab::Calendar), "", ClockBackground::Theme, 0.3, 0.999));
        for theme in ["solid 777777", "solid FFD400", "gradient 4338CA BE185D", "gradient FF0000 FFFF00 00FF00 00FFFF 0000FF"] {
            frames.push((View::Open(Tab::Calendar), theme, ClockBackground::Theme, 1.0, 1.0));
        }
        frames.push((View::Open(Tab::Clock), "", ClockBackground::Color(0xFFD400), 1.0, 1.0));
        frames.push((View::Open(Tab::Media), "", ClockBackground::Theme, 1.0, 0.25));
        frames.push((View::Open(Tab::Media), "", ClockBackground::Theme, 1.0, 0.55));
        frames.push((View::Open(Tab::Calendar), "", ClockBackground::Theme, 0.35, 1.0));
        frames.push((View::Open(Tab::Clock), "", ClockBackground::Image(picture), 1.0, 1.0));
        frames.push((View::Open(Tab::Weather), "search", ClockBackground::Theme, 1.0, 1.0));

        for theme in ["gradient 4338CA BE185D", "gradient FFFFFF FFB347 101014", "gradient FF0000 FFFF00 00FF00 00FFFF 0000FF"] {
            frames.push((View::Gradient, theme, ClockBackground::Theme, 1.0, 1.0));
        }
        for theme in ["solid 08080A", "gradient FFFFFF 101014"] {
            frames.push((View::Open(Tab::Mixer), theme, ClockBackground::Theme, 1.0, 1.0));
            frames.push((View::Arrange, theme, ClockBackground::Theme, 1.0, 1.0));
        }
        for theme in ["solid 08080A", "stopwatch", "countdown"] {
            frames.push((View::Open(Tab::Timer), theme, ClockBackground::Theme, 1.0, 1.0));
        }
        frames.push((View::Clock, "countdown", ClockBackground::Theme, 1.0, 1.0));
        frames.push((View::Toast(Toast::TimeUp(25)), "", ClockBackground::Theme, 1.0, 1.0));
        frames.push((View::Open(Tab::Mixer), "outputs", ClockBackground::Theme, 1.0, 1.0));
        for theme in ["solid 08080A", "gradient FFFFFF 101014", "muted 08080A"] {
            frames.push((View::Open(Tab::Call), theme, ClockBackground::Theme, 1.0, 1.0));
        }
        for theme in ["2players", "3players", "5players"] {
            frames.push((View::Open(Tab::Media), theme, ClockBackground::Theme, 1.0, 1.0));
        }
        frames.push((View::Open(Tab::Mixer), "page", ClockBackground::Theme, 1.0, 1.0));
        frames.push((View::Arrange, "hidden", ClockBackground::Theme, 1.0, 1.0));
        frames.push((View::Playing, "short", ClockBackground::Theme, 1.0, 1.0));
        frames.push((View::Playing, "bare", ClockBackground::Theme, 1.0, 1.0));
        frames.push((View::Clock, "bare", ClockBackground::Theme, 1.0, 1.0));

        let (w, h) = (SURFACE.0 as usize, SURFACE.1 as usize);
        let columns = 4;
        let rows = frames.len().div_ceil(columns);
        let mut sheet = vec![90u8; w * columns * h * rows * 4];
        for (i, (view, theme, clock, view_time, song_time)) in frames.into_iter().enumerate() {
            if theme == "search" {
                app.search = Some(Search { query: "athens".into(), typed: None });
            }
            let mut shared = shared.clone();
            if theme == "short" || theme == "bare" {
                app.search = None;
                shared.media.as_mut().unwrap().title = "Social Apocalypse".into();
                (shared.microphone, shared.camera) = (theme == "short", false);
                if theme == "bare" {
                    shared.mouse = None;
                }
            }
            if theme == "page" {
                shared.apps.as_mut().unwrap().truncate(3);
            }
            if view == View::Open(Tab::Call) {
                let icon = Some(cover([88, 101, 242], [88, 101, 242]).unwrap());
                let app = shared.apps.as_ref().unwrap()[0].id.clone();
                let muted = theme.starts_with("muted");
                shared.call = Some(call::Call { app, name: "Discord".into(), icon, microphone: "".into(), muted, muted_here: muted });
                shared.levels = std::array::from_fn(|i| ((i as f32 * 0.7).sin() * (i as f32 * 0.23).cos()).abs());
            }
            if let Some(count) = ["2players", "3players", "5players"].iter().position(|t| *t == theme) {
                let colors = [[30, 215, 96], [234, 67, 53], [66, 133, 244], [255, 153, 0], [160, 80, 220]];
                let icon = |i: usize| (i != 2).then(|| cover(colors[i], colors[i]).unwrap());
                shared.players = (0..[2, 3, 5][count])
                    .map(|i| Player { id: i.to_string(), icon: icon(i), current: i == count })
                    .collect();
            }
            app.choosing_output = theme == "outputs";
            app.timer = Timer::default();
            if theme == "stopwatch" {
                app.timer.act(timer::Action::Stopwatch(true), Instant::now());
            }
            if theme == "countdown" {
                app.timer.act(timer::Action::Toggle, Instant::now() - Duration::from_secs(100));
            }
            if theme == "hidden" {
                [Tab::Calendar, Tab::Clock].into_iter().for_each(|t| toggle_card(&mut app.settings.cards, t));
                app.arrange_cards();
                app.moving_card = Some((Tab::Weather, 0.0));
                app.tiles[Tab::Weather as usize] -= 25.0;
            }
            app.view = view;
            let colors: Vec<u32> = theme.split(' ').skip(1).map(|c| u32::from_str_radix(c, 16).unwrap()).collect();
            app.settings.theme = if colors.len() > 1 { settings::Theme::Gradient } else { settings::Theme::Solid };
            app.settings.solid = colors.first().copied().unwrap_or(0x08080A);
            if colors.len() > 1 {
                app.settings.gradient = colors;
            }
            if matches!(app.view, View::Gradient | View::Arrange | View::Open(Tab::Mixer | Tab::Timer | Tab::Call)) {
                app.search = None;
            }
            app.settings.clock = clock;
            assert!(app.load_clock_picture());
            app.leaving = View::Open(if song_time == 0.999 { Tab::Weather } else { Tab::Clock });
            app.slide = 1.0;
            app.view_time = view_time;
            app.song = Fading { now: (shared.media.as_ref().unwrap().title.clone(), "The Artist".into()), before: ("Song that is leaving".into(), "Old artist".into()), t: song_time };
            app.cover.now = shared.media.as_ref().unwrap().art.clone();
            app.cover.t = song_time;
            let size = app.view_size(&app.view, &shared, &now);
            (app.width.value, app.height.value) = size;
            app.look = app.target_look(&shared);
            let _ = app.paint(&shared, &now); // there is no window to present to
            // Discord is at 100%: the half of the knob beyond the bar's end must still be the slider.
            if app.view == View::Open(Tab::Call) || (app.view == View::Open(Tab::Mixer) && !app.choosing_output) {
                let slider = app.hits.iter().find(|h| matches!(h.1, Hit::Level(0))).unwrap().0;
                let on_knob = app.hits.iter().find(|h| h.0.contains(306.0, slider.y + slider.h / 2.0)).unwrap();
                assert!(matches!(on_knob.1, Hit::Level(0)));
            }
            for (y, line) in app.canvas.pixels().chunks_exact(w * 4).enumerate() {
                let start = ((i / columns * h + y) * columns + i % columns) * w * 4;
                for (out, p) in sheet[start..start + w * 4].chunks_exact_mut(4).zip(line.chunks_exact(4)) {
                    for c in 0..3 {
                        out[c] = (p[c] as u32 + out[c] as u32 * (255 - p[3] as u32) / 255).min(255) as u8;
                    }
                }
            }
        }
        save_bmp("cards.bmp", w * columns, h * rows, &sheet);

        // Every card must leave quickly: a frame that takes longer than the display's stretches the fade.
        app.search = None;
        app.settings.clock = ClockBackground::Theme;
        for tab in app.tabs(&shared) {
            (app.leaving, app.view, app.view_time) = (View::Open(tab), View::Open(Tab::Clock), 0.2);
            let _ = app.paint(&shared, &now); // fills the caches
            let start = Instant::now();
            for i in 0..20 {
                app.view_time = i as f32 / 20.0; // sliding, as in real use
                let _ = app.paint(&shared, &now);
            }
            let frame = start.elapsed() / 20;
            println!("leaving {tab:?}: {frame:?} per frame");
            assert!(frame < Duration::from_millis(4), "{tab:?} takes {frame:?}");
        }
    }

    /// Draws made-up content with the real code and animations, at twice the size.
    #[test]
    #[ignore = "writes raw frames for tools/showcase.py to the temp folder"]
    fn showcase() {
        use crate::weather::{Day, Weather};
        use std::io::Write;
        const SCALE: f32 = 2.0;
        const DT: f32 = 0.04;
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let (from, to) = ([255.0, 126.0, 95.0], [64.0, 32.0, 120.0]);
        let pixels = (0..160 * 160).flat_map(|i| {
            let (x, y) = ((i % 160) as f32 / 160.0, (i / 160) as f32 / 160.0);
            let sun = (x - 0.5).powi(2) + (y - 0.45).powi(2) < 0.05 && !(y > 0.45 && (y * 40.0) as i32 % 3 == 0);
            let c = |k: usize| if sun { [255.0, 214.0, 140.0][k] } else { from[k] + (to[k] - from[k]) * y };
            [c(2) as u8, c(1) as u8, c(0) as u8, 255]
        });
        let art = Arc::new(Image { width: 160, height: 160, pixels: pixels.collect() });
        let day = |d, code, high, low| Day { date: [2027, 6, d], code, high, low };
        let icon = |path: &str| mixer::describe(&path.replace("~", &std::env::var("APPDATA").unwrap())).1;
        let apps = [
            ("Discord", "shell:AppsFolder\\com.squirrel.Discord.Discord", 1.0),
            ("Google Chrome", "shell:AppsFolder\\Chrome", 0.45),
            ("Spotify", "~\\Spotify\\Spotify.exe", 0.7),
            ("Steam", "C:\\Program Files (x86)\\Steam\\steam.exe", 0.3),
        ]
        .map(|(name, path, level)| mixer::AppVolume { id: name.into(), name: name.into(), icon: icon(path), level, muted: false });
        let discord = apps[0].icon.clone();
        let player = |i: usize| Player { id: i.to_string(), icon: apps[i].icon.clone(), current: i == 2 };
        let mut shared = Shared {
            players: vec![player(1), player(2)],
            outputs: vec![mixer::Output { id: "a".into(), name: "Headphones".into(), current: true }],
            media: Some(Media {
                title: "Little Island".into(), artist: "The Windy Isles".into(), playing: true, position: 84.0, duration: 211.0,
                art: Some(art.clone()),
            }),
            cpu: 0.24, gpu: 0.41, memory: 0.52, download: 12.4e6, upload: 840e3,
            mouse: Some(mice::Battery { percent: 82, charging: false }),
            weather: Some(Weather {
                temperature: 26.4, feels: 27.0, wind: 11.0, code: 1, daytime: true,
                days: vec![day(18, 0, 28.0, 19.0), day(19, 1, 29.0, 20.0), day(20, 2, 27.0, 19.0), day(21, 61, 23.0, 17.0), day(22, 0, 27.0, 18.0)],
            }),
            call: Some(call::Call {
                app: "Discord".into(), name: "Discord".into(), icon: discord, microphone: "".into(), muted: false, muted_here: false,
            }),
            apps: Some(apps.to_vec()),
            ..Default::default()
        };
        let now = SYSTEMTIME { wYear: 2027, wMonth: 6, wDay: 18, wDayOfWeek: 5, wHour: 9, wMinute: 41, ..Default::default() };
        let place = Place { name: "Santorini, Greece".into(), latitude: 0.0, longitude: 0.0 };
        let settings = Settings { place: Some(place), ..Default::default() };
        let mut app = App::new(HWND::default(), State::default(), channel().0, channel().0, channel().0, settings).unwrap();
        app.monitors.iter_mut().for_each(|m| m.scale = SCALE);
        app.song = Fading::new(("Little Island".into(), "The Windy Isles".into()));
        app.cover = Fading::new(Some(art));
        app.timer.act(timer::Action::Set(25), Instant::now());
        app.timer.act(timer::Action::Toggle, Instant::now() - Duration::from_secs(700));

        let folder = std::env::temp_dir().join("windyisle_showcase");
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let save = |app: &App, name: &str| {
            let size = (SURFACE.0 * SCALE, SURFACE.1 * SCALE);
            let mut file = std::fs::File::create(folder.join(name)).unwrap();
            write!(file, "{} {}\n", size.0, size.1).unwrap();
            file.write_all(app.canvas.pixels()).unwrap();
        };
        let notice = Toast::Notice { app: "Phone Link".into(), title: "Maria".into(), body: "See you at the beach at six!".into(), quiet: false, id: "".into() };
        let scenes = [
            ("pill", View::Playing, 1.2), ("song", View::Open(Tab::Media), 3.0), ("call", View::Open(Tab::Call), 2.4),
            ("clock", View::Open(Tab::Clock), 1.2), ("timer", View::Open(Tab::Timer), 1.8), ("calendar", View::Open(Tab::Calendar), 1.4),
            ("weather", View::Open(Tab::Weather), 1.8), ("mixer", View::Open(Tab::Mixer), 1.8), ("system", View::Open(Tab::System), 1.6),
            ("pill2", View::Playing, 1.0), ("notice", View::Toast(notice), 2.0),
        ];
        (app.view, app.view_time, app.look) = (View::Playing, 1.0, app.target_look(&shared));
        (app.width.value, app.height.value) = app.view_size(&View::Playing, &shared, &now);
        let (mut time, mut frame) = (0.0f32, 0);
        for (name, view, seconds) in scenes {
            if view != app.view {
                app.slide = if matches!((&app.view, &view), (View::Open(_), View::Open(_))) { 1.0 } else { 0.0 };
                app.leaving = std::mem::replace(&mut app.view, view);
                app.view_time = 0.0;
            }
            for _ in 0..(seconds / DT) as i32 {
                let (w, h) = app.view_size(&app.view, &shared, &now);
                // Small steps, as on screen: the springs are not stable at 25 frames a second.
                for _ in 0..4 {
                    app.width.step(w, DT / 4.0);
                    app.height.step(h, DT / 4.0);
                }
                app.view_time = (app.view_time + DT / VIEW_FADE).min(1.0);
                let goal = app.target_look(&shared);
                app.look.approach(&goal, 1.0 - (-7.0 * DT).exp());
                let media = shared.media.as_mut().unwrap();
                media.position += DT as f64;
                let media = media.clone();
                app.step_progress(&media, DT);
                app.bars = std::array::from_fn(|i| 0.55 + 0.4 * ((time * (5.0 + i as f32 * 1.7)).sin() * (time * 3.1 + i as f32).cos()));
                shared.levels = std::array::from_fn(|i| {
                    let t = time + i as f32 * DT;
                    ((t * 9.0).sin() * (t * 2.3).sin()).abs() * 0.9
                });
                app.paint(&shared, &now).ok(); // there is no window to present to
                save(&app, &format!("frame{frame:04}"));
                (time, frame) = (time + DT, frame + 1);
            }
            save(&app, name);
        }
    }

    pub fn save_bmp(name: &str, width: usize, height: usize, pixels: &[u8]) -> String {
        let mut file = b"BM".to_vec();
        let size = pixels.len() as i32;
        for v in [54 + size, 0, 54, 40, width as i32, -(height as i32), 1 | 32 << 16, 0, size, 0, 0, 0, 0] {
            file.extend(v.to_le_bytes());
        }
        file.extend(pixels);
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, file).unwrap();
        path.to_str().unwrap().into()
    }
}
