//! What each view looks like.
use std::time::Instant;

use windows::Win32::Foundation::SYSTEMTIME;
use windows::core::w;

use crate::draw::{Align, Rect};
use crate::mixer::AppVolume;
use crate::settings::ClockBackground;
use crate::sources::*;
use crate::theme::*;
use crate::timer::Action;
use crate::weather::{Weather, describe};
use crate::{
    App, CARD, Hit, Tab, View, date_text, days_in_month, duration_text, first_weekday, month_offset,
    percent_text, smooth, time_text,
};

/// Space at both ends of the resting pill, and between the things in it.
const EDGE: f32 = 13.0;
const GAP: f32 = 10.0;
const LONGEST_TITLE: f32 = 160.0;
const DOT: f32 = 6.0;

/// How far the progress bar and sliders can be grabbed beyond their ends, where half of the handle is.
pub const GRAB_EDGE: f32 = 8.0;
pub const WAVELENGTH: f32 = 24.0;

/// Points of the played part, from `from` to `to`. `height` is 0 for a straight line and 1 for the full wave.
fn wave(from: f32, to: f32, y: f32, height: f32, phase: f32) -> Vec<(f32, f32)> {
    let steps = ((to - from) / 1.5).ceil() as usize;
    (0..=steps)
        .map(|i| {
            let x = from + (to - from) * i as f32 / steps.max(1) as f32;
            // Flat at both ends, so the wave starts on the line and ends at the handle's middle.
            let ends = smooth((x - from).min(to - x) / 14.0);
            (x, y + 3.2 * height * ends * ((x - from - phase) / WAVELENGTH * std::f32::consts::TAU).sin())
        })
        .collect()
}

/// Left edge and size of every player's icon. All of them fit in front of the "previous" button.
fn player_places(left: f32, count: usize, current: Option<usize>) -> Vec<(f32, f32)> {
    const ROOM: f32 = 88.0;
    const GAP: f32 = 7.0;
    let size = |i| if current == Some(i) { 28.0 } else { 19.0 };
    let total = (0..count).map(size).sum::<f32>() + GAP * (count as f32 - 1.0);
    let scale = (ROOM / total).min(1.0);
    let mut x = left;
    (0..count)
        .map(|i| {
            let place = (x, size(i) * scale);
            x += (size(i) + GAP) * scale;
            place
        })
        .collect()
}

fn battery_color(percent: u8, charging: bool, normal: Paint) -> Paint {
    match percent {
        _ if charging => GREEN.into(),
        0..=20 => RED.into(),
        _ => normal,
    }
}

fn speed_text(bytes: f64) -> String {
    let kilobytes = bytes / 1024.0;
    if kilobytes < 1000.0 { format!("{kilobytes:.0} KB/s") } else { format!("{:.1} MB/s", kilobytes / 1024.0) }
}

impl App {
    pub fn paint_view(&mut self, view: &View, pill: Rect, shared: &Shared, now: &SYSTEMTIME) {
        let (w, h) = self.view_size(view, shared, now);
        let a = Rect::new(pill.x + (pill.w - w) / 2.0, pill.y, w, h);
        match view {
            View::Clock | View::Playing => {
                let main = Rect { w: a.w - self.extras_width(shared) - EDGE, ..a };
                if *view == View::Clock { self.paint_resting(main, now) } else { self.paint_playing(main) }
                self.paint_extras(Rect::new(main.x + main.w, a.y, a.w - main.w, a.h), shared);
            }
            View::Toast(toast) => self.paint_toast(a, toast),
            View::Gradient => self.paint_gradient(a),
            View::Arrange => self.paint_arrange(a),
            View::Open(tab) => {
                match tab {
                    Tab::Media => self.paint_media(a, shared),
                    Tab::Clock => self.paint_clock(a, pill, now),
                    Tab::Calendar => self.paint_calendar(a, now),
                    Tab::Weather if self.search.is_some() => self.paint_search(a, shared),
                    Tab::Weather => self.paint_weather(a, shared),
                    Tab::Timer => self.paint_timer(a),
                    Tab::Mixer => self.paint_mixer(a, shared),
                    Tab::System => self.paint_system(a, shared),
                    Tab::Call => self.paint_call(a, shared),
                }
            }
        }
    }

    /// The resting pill is exactly as wide as what it shows.
    pub fn resting_width(&self, view: &View, shared: &Shared, now: &SYSTEMTIME) -> f32 {
        let c = &self.canvas;
        let main = match (view, &shared.media) {
            (View::Playing, Some(media)) => 36.0 + c.measure(&media.title, 12.0, true).min(LONGEST_TITLE) + GAP + 21.0,
            _ => EDGE + c.measure(&time_text(now), 14.0, true) + GAP + c.measure(&date_text(now, w!("ddd d MMM")), 12.0, false),
        };
        main + self.extras_width(shared) + EDGE
    }

    fn extras_width(&self, shared: &Shared) -> f32 {
        let timer = self.timer.pill(Instant::now()).map_or(0.0, |t| GAP + 17.0 + self.canvas.measure(&t, 12.0, true));
        let mouse = shared.mouse.map_or(0.0, |m| GAP + 16.0 + self.canvas.measure(&format!("{}%", m.percent), 12.0, true));
        timer + mouse + (GAP - 2.0 + DOT) * (shared.microphone as u8 + shared.camera as u8) as f32
    }

    /// `a` starts where the clock or song ends.
    fn paint_extras(&self, a: Rect, shared: &Shared) {
        let mut x = a.x;
        if let Some(text) = self.timer.pill(Instant::now()) {
            let w = self.canvas.measure(&text, 12.0, true);
            x += GAP;
            self.canvas.icon('\u{E916}', Rect::new(x - 1.0, a.y, 16.0, a.h), 13.0, INK);
            self.canvas.label(&text, Rect::new(x + 17.0, a.y, w, a.h), 12.0, true, Align::Left, INK);
            x += 17.0 + w;
        }
        if let Some(mouse) = shared.mouse {
            let color = battery_color(mouse.percent, mouse.charging, DIM);
            let text = format!("{}%", mouse.percent);
            let w = self.canvas.measure(&text, 12.0, true);
            x += GAP;
            self.canvas.icon('\u{E962}', Rect::new(x - 1.0, a.y, 16.0, a.h), 13.0, color);
            self.canvas.label(&text, Rect::new(x + 16.0, a.y, w, a.h), 12.0, true, Align::Left, DIM);
            x += 16.0 + w;
        }
        for (on, color) in [(shared.camera, GREEN), (shared.microphone, ORANGE)] {
            if on {
                x += GAP - 2.0;
                // The ring keeps the dot visible on a background of its own colour.
                self.canvas.fill(Rect::new(x - 1.0, a.y + 13.0, DOT + 2.0, DOT + 2.0), DOT / 2.0 + 1.0, Paint::Ink(0.5));
                self.canvas.fill(Rect::new(x, a.y + 14.0, DOT, DOT), DOT / 2.0, color);
                x += DOT;
            }
        }
    }

    fn paint_resting(&self, a: Rect, now: &SYSTEMTIME) {
        let r = Rect::new(a.x + EDGE, a.y, a.w - EDGE, a.h);
        self.canvas.label(&time_text(now), r, 14.0, true, Align::Left, INK);
        self.canvas.label(&date_text(now, w!("ddd d MMM")), r, 12.0, false, Align::Right, DIM);
    }

    fn paint_playing(&mut self, a: Rect) {
        self.paint_cover(Rect::new(a.x + 6.0, a.y + 6.0, 22.0, 22.0), 7.0);
        self.paint_song(Rect::new(a.x + 36.0, a.y, a.w - 36.0 - GAP - 21.0, a.h), 12.0, 9.0, false);
        self.paint_bars(Rect::new(a.x + a.w - 21.0, a.y + 9.0, 21.0, 16.0));
    }

    /// Cross-fades from the previous cover to the current one.
    fn paint_cover(&mut self, r: Rect, radius: f32) {
        let (base, t) = (self.canvas.opacity, smooth(self.cover.t));
        // A new cover hides the old one by itself, but the empty placeholder is see-through.
        let before = if self.cover.now.is_some() && t < 1.0 { 1.0 } else { 1.0 - t };
        for (cover, opacity) in [(self.cover.before.clone(), before), (self.cover.now.clone(), t)] {
            if opacity == 0.0 {
                continue;
            }
            self.canvas.opacity = base * opacity;
            let drawn = cover.is_some_and(|c| self.canvas.picture(&c, r, r, radius).is_ok());
            if !drawn {
                self.canvas.fill(r, radius, Paint::Ink(0.2));
                self.canvas.icon('\u{E8D6}', r, r.h * 0.45, INK);
            }
        }
        self.canvas.opacity = base;
    }

    /// Title, and artist below it; the previous song rises out while the new one rises in.
    fn paint_song(&mut self, r: Rect, size: f32, travel: f32, artist: bool) {
        let (base, t) = (self.canvas.opacity, self.song.t);
        for (song, opacity, offset) in [
            (&self.song.before, 1.0 - smooth(t / 0.5), -travel * smooth(t)),
            (&self.song.now, smooth((t - 0.3) / 0.7), travel * (1.0 - smooth(t))),
        ] {
            self.canvas.opacity = base * opacity;
            let title = Rect { y: r.y + offset, ..r };
            self.canvas.label(&song.0, title, size, true, Align::Left, INK);
            if artist {
                let below = Rect { y: title.y + 22.0, ..title };
                self.canvas.label(&song.1, below, 13.0, false, Align::Left, DIM);
            }
        }
        self.canvas.opacity = base;
    }

    fn paint_bars(&self, r: Rect) {
        let pitch = r.w / BANDS as f32;
        for (i, level) in self.bars.iter().enumerate() {
            let h = 3.0 + level * (r.h - 3.0);
            let bar = Rect::new(r.x + i as f32 * pitch, r.y + (r.h - h) / 2.0, pitch - 1.6, h);
            let accent = self.look.accent;
            self.canvas.fill(bar, bar.w / 2.0, Paint::Ink(1.0 - accent[3]));
            self.canvas.fill(bar, bar.w / 2.0, accent);
        }
    }

    fn hovered(&self, r: Rect) -> bool {
        r.contains(self.cursor.0, self.cursor.1)
    }

    fn paint_media(&mut self, a: Rect, shared: &Shared) {
        let Some(media) = &shared.media else { return }; // the song ended while this card was fading out
        self.paint_cover(Rect::new(a.x + 18.0, a.y + 18.0, 62.0, 62.0), 14.0);
        self.paint_song(Rect::new(a.x + 94.0, a.y + 26.0, a.w - 154.0, 22.0), 15.0, 14.0, true);
        self.paint_bars(Rect::new(a.x + a.w - 46.0, a.y + 38.0, 27.0, 22.0));

        let (ink, dim) = (INK, DIM);
        if media.duration > 0.0 {
            let y = a.y + 92.0;
            let bar = Rect::new(a.x + 62.0, y + 5.5, a.w - 124.0, 5.0);
            self.paint_progress(bar);
            let left = Rect::new(a.x + 10.0, y, 44.0, 16.0);
            self.canvas.label(&duration_text(self.seeking.map_or(media.position, |_| self.progress as f64 * media.duration)), left, 11.0, false, Align::Right, dim);
            let right = Rect::new(a.x + a.w - 54.0, y, 44.0, 16.0);
            self.canvas.label(&duration_text(media.duration), right, 11.0, false, Align::Left, dim);
            // Wider than the bar, so the handle can also be grabbed at both ends.
            let wide = Rect::new(bar.x - GRAB_EDGE, y - 2.0, bar.w + 2.0 * GRAB_EDGE, 20.0);
            self.hits.push((wide, Hit::Seek(media.duration)));
        }

        let toggle = if media.playing { '\u{E769}' } else { '\u{E768}' };
        for (i, (glyph, size, hit)) in
            [('\u{E892}', 17.0, Hit::Previous), (toggle, 23.0, Hit::Toggle), ('\u{E893}', 17.0, Hit::Next)]
                .into_iter()
                .enumerate()
        {
            let r = Rect::new(a.x + a.w / 2.0 - 20.0 + (i as f32 - 1.0) * 62.0, a.y + 118.0, 40.0, 40.0);
            if self.hovered(r) {
                self.canvas.fill(r, 20.0, Paint::Ink(0.12));
            }
            self.canvas.icon(glyph, r, size, ink);
            self.hits.push((r, hit));
        }
        if shared.players.len() > 1 {
            self.paint_players(a.x + 18.0, a.y + 138.0, &shared.players);
        }
    }

    /// The apps the card can control, the current one larger; a click changes to another.
    fn paint_players(&mut self, x: f32, middle: f32, players: &[Player]) {
        let current = players.iter().position(|p| p.current);
        for (i, (player, (x, size))) in players.iter().zip(player_places(x, players.len(), current)).enumerate() {
            let hit = Rect::new(x - 2.0, middle - 16.0, size + 4.0, 32.0);
            let size = if self.hovered(hit) && !player.current { size + 3.0 } else { size };
            let r = Rect::new(hit.x + hit.w / 2.0 - size / 2.0, middle - size / 2.0, size, size);
            let drawn = player.icon.as_ref().is_some_and(|image| self.canvas.picture(image, r, r, size * 0.2).is_ok());
            if !drawn {
                self.canvas.icon('\u{E8D6}', r, size * 0.75, INK);
            }
            self.hits.push((hit, Hit::Player(i)));
        }
    }

    /// A wave up to the current position, an upright handle there, and a straight line for the rest.
    fn paint_progress(&self, r: Rect) {
        const GAP: f32 = 6.0; // on both sides of the handle
        let (x, y) = (r.x + r.w * self.progress.clamp(0.0, 1.0), r.y + r.h / 2.0);
        let rest = r.x + r.w - x - GAP;
        if rest > 0.0 {
            self.canvas.fill(Rect::new(x + GAP, y - 2.0, rest, 4.0), 2.0, Paint::Ink(0.2));
        }
        if x - GAP > r.x {
            // Without the wave the handle still shows the position.
            let _ = self.canvas.line(&wave(r.x, x - GAP, y, self.wave, self.wave_phase), 4.0, INK);
        }
        let wide = Rect::new(r.x - GRAB_EDGE, r.y - 7.5, r.w + 2.0 * GRAB_EDGE, 20.0);
        let h = if self.seeking.is_some() || self.hovered(wide) { 20.0 } else { 16.0 };
        self.canvas.fill(Rect::new(x - 2.0, y - h / 2.0, 4.0, h), 2.0, INK);
    }

    fn paint_clock(&mut self, a: Rect, pill: Rect, now: &SYSTEMTIME) {
        if matches!(self.settings.clock, ClockBackground::Image(_))
            && let Some(picture) = self.clock_picture.clone()
        {
            let radius = (pill.h / 2.0).min(crate::MAX_RADIUS);
            // Grow with the spring's overshoot so no edge shows.
            let place = if pill.w > a.w || pill.h > a.h { pill } else { a };
            if self.canvas.picture(&picture, place, pill, radius).is_ok() {
                self.canvas.fill(pill, radius, [0.0, 0.0, 0.0, 0.38]);
            }
        }
        let time = Rect::new(a.x, a.y + 34.0, a.w, 72.0);
        self.canvas.label(&time_text(now), time, 62.0, true, Align::Center, INK);
        let date = Rect::new(a.x, a.y + 112.0, a.w, 24.0);
        self.canvas.label(&date_text(now, w!("dddd, d MMMM")), date, 16.0, false, Align::Center, INK);
    }

    fn paint_calendar(&self, a: Rect, now: &SYSTEMTIME) {
        let side = Rect::new(a.x + 24.0, a.y + 26.0, 106.0, 20.0);
        self.canvas.label(&date_text(now, w!("dddd")), side, 14.0, true, Align::Left, DIM);
        let day = Rect { y: side.y + 22.0, h: 62.0, ..side };
        self.canvas.label(&now.wDay.to_string(), day, 54.0, true, Align::Left, INK);
        let month = Rect { y: day.y + 66.0, ..side };
        self.canvas.label(&date_text(now, w!("MMMM yyyy")), month, 13.0, false, Align::Left, DIM);

        let first = first_weekday();
        let (w, h) = (31.5, 22.0);
        let cell = |col: u16, row: u16| {
            Rect::new(a.x + 138.0 + col as f32 * w, a.y + 12.0 + row as f32 * h, w, h)
        };
        for col in 0..7 {
            // GetDateFormatEx works the weekday out from the date; 1 January 2023 was a Sunday.
            let day = SYSTEMTIME { wYear: 2023, wMonth: 1, wDay: 1 + (first + col) % 7, ..Default::default() };
            self.canvas.label(&date_text(&day, w!("ddd")), cell(col, 0), 10.0, false, Align::Center, DIM);
        }
        let offset = month_offset(now.wDayOfWeek, now.wDay, first);
        for day in 1..=days_in_month(now.wYear, now.wMonth) {
            let slot = offset + day - 1;
            let r = cell(slot % 7, 1 + slot / 7);
            let today = day == now.wDay;
            if today {
                self.canvas.fill(Rect::new(r.x + r.w / 2.0 - 10.5, r.y + 0.5, 21.0, 21.0), 10.5, INK);
            }
            let color = if today { Paint::Paper } else { INK };
            self.canvas.label(&day.to_string(), r, 11.5, today, Align::Center, color);
        }
    }

    fn paint_weather(&mut self, a: Rect, shared: &Shared) {
        let Some(place) = self.settings.place.clone() else {
            let r = Rect::new(a.x + a.w / 2.0 - 90.0, a.y + 84.0, 180.0, 36.0);
            let heading = Rect::new(a.x, a.y + 44.0, a.w, 24.0);
            self.canvas.label("Where are you?", heading, 15.0, true, Align::Center, INK);
            self.canvas.fill(r, 18.0, Paint::Ink(if self.hovered(r) { 0.24 } else { 0.14 }));
            self.canvas.label("Choose city", r, 13.0, true, Align::Center, INK);
            return self.hits.push((r, Hit::EditPlace));
        };
        let name = Rect::new(a.x + 196.0, a.y + 14.0, a.w - 212.0, 24.0);
        if self.hovered(name) {
            self.canvas.fill(name, 8.0, Paint::Ink(0.12));
        }
        let inner = Rect::new(name.x + 6.0, name.y, name.w - 30.0, name.h);
        self.canvas.label(&place.name, inner, 13.0, true, Align::Right, INK);
        self.canvas.icon('\u{E70F}', Rect::new(name.x + name.w - 22.0, name.y, 18.0, name.h), 10.0, DIM);
        self.hits.push((name, Hit::EditPlace));

        let Some(weather) = &shared.weather else {
            let text = if shared.weather_failed { "Can't reach the weather service. Retrying every minute." } else { "Loading..." };
            let r = Rect::new(a.x + 20.0, a.y + 76.0, a.w - 40.0, 24.0);
            return self.canvas.label(text, r, 13.0, false, Align::Center, DIM);
        };
        self.paint_forecast(a, weather);
    }

    fn paint_forecast(&self, a: Rect, weather: &Weather) {
        let (emoji, words) = describe(weather.code, weather.daytime);
        // A missing icon is no reason to drop the card.
        let _ = self.canvas.emoji(emoji, Rect::new(a.x + 18.0, a.y + 16.0, 56.0, 56.0), 38.0);
        let now = Rect::new(a.x + 82.0, a.y + 16.0, 110.0, 56.0);
        self.canvas.label(&format!("{:.0}°", weather.temperature), now, 42.0, true, Align::Left, INK);
        let line = Rect::new(a.x + 170.0, a.y + 40.0, a.w - 192.0, 18.0);
        self.canvas.label(words, line, 12.5, false, Align::Right, INK);
        let details = format!("Feels {:.0}°, wind {:.0} km/h", weather.feels, weather.wind);
        self.canvas.label(&details, Rect { y: line.y + 17.0, ..line }, 11.5, false, Align::Right, DIM);

        let w = (a.w - 32.0) / weather.days.len().max(1) as f32;
        for (i, day) in weather.days.iter().enumerate() {
            let column = Rect::new(a.x + 16.0 + i as f32 * w, a.y + 88.0, w, 18.0);
            let [year, month, number] = day.date;
            let date = SYSTEMTIME { wYear: year, wMonth: month, wDay: number, ..Default::default() };
            self.canvas.label(&date_text(&date, w!("ddd")), column, 11.5, false, Align::Center, DIM);
            let icon = Rect { y: column.y + 18.0, h: 26.0, ..column };
            let _ = self.canvas.emoji(describe(day.code, true).0, icon, 18.0);
            let range = Rect { y: icon.y + 27.0, ..column };
            let left = Rect { w: w / 2.0 - 2.0, ..range };
            self.canvas.label(&format!("{:.0}°", day.high), left, 12.0, true, Align::Right, INK);
            let right = Rect { x: range.x + w / 2.0 + 3.0, w: w / 2.0 - 3.0, ..range };
            self.canvas.label(&format!("{:.0}°", day.low), right, 12.0, false, Align::Left, DIM);
        }
    }

    fn paint_editor_top(&mut self, a: Rect, title: &str) {
        let heading = Rect::new(a.x + 24.0, a.y + 16.0, 200.0, 28.0);
        self.canvas.label(title, heading, 15.0, true, Align::Left, INK);
        let done = Rect::new(a.x + a.w - 88.0, a.y + 16.0, 66.0, 28.0);
        self.canvas.fill(done, 14.0, Paint::Ink(if self.hovered(done) { 0.3 } else { 0.18 }));
        self.canvas.label("Done", done, 12.5, true, Align::Center, INK);
        self.hits.push((done, Hit::Done));
    }

    fn button(&mut self, r: Rect, text: &str, strong: bool, hit: Hit) {
        let strength = if strong { 0.26 } else { 0.12 } + if self.hovered(r) { 0.1 } else { 0.0 };
        self.canvas.fill(r, r.h / 2.0, Paint::Ink(strength));
        self.canvas.label(text, r, 12.5, true, Align::Center, INK);
        self.hits.push((r, hit));
    }

    fn paint_timer(&mut self, a: Rect) {
        let now = Instant::now();
        let middle = a.x + a.w / 2.0;
        let stopwatch = self.timer.stopwatch;
        self.button(Rect::new(middle - 96.0, a.y + 12.0, 94.0, 24.0), "Timer", !stopwatch, Hit::Timer(Action::Stopwatch(false)));
        self.button(Rect::new(middle + 2.0, a.y + 12.0, 94.0, 24.0), "Stopwatch", stopwatch, Hit::Timer(Action::Stopwatch(true)));

        let time = Rect::new(a.x + 60.0, a.y + 40.0, a.w - 120.0, 56.0);
        self.canvas.label(&self.timer.text(now), time, 46.0, true, Align::Center, INK);
        let started = self.timer.started(now);
        let line = a.y + 102.0;
        if !stopwatch && started {
            self.canvas.bar(Rect::new(a.x + 60.0, line + 8.0, a.w - 120.0, 5.0), self.timer.progress(now), INK, Paint::Ink(0.2));
        } else if !stopwatch {
            for (x, glyph, minutes) in [(a.x + 40.0, '\u{E738}', -1), (a.x + a.w - 70.0, '\u{E710}', 1)] {
                let r = Rect::new(x, a.y + 54.0, 30.0, 30.0);
                self.canvas.fill(r, 15.0, Paint::Ink(if self.hovered(r) { 0.24 } else { 0.12 }));
                self.canvas.icon(glyph, r, 12.0, INK);
                self.hits.push((r, Hit::Timer(Action::Add(minutes))));
            }
            for (i, minutes) in [1, 5, 10, 25, 60].into_iter().enumerate() {
                let r = Rect::new(middle - 155.0 + i as f32 * 63.0, line, 58.0, 22.0);
                self.button(r, &format!("{minutes} min"), self.timer.minutes == minutes, Hit::Timer(Action::Set(minutes)));
            }
        }

        let start = if self.timer.running() { "Pause" } else if started { "Resume" } else { "Start" };
        let y = a.y + 132.0;
        if started {
            self.button(Rect::new(middle - 104.0, y, 100.0, 30.0), "Reset", false, Hit::Timer(Action::Reset));
            self.button(Rect::new(middle + 4.0, y, 100.0, 30.0), start, true, Hit::Timer(Action::Toggle));
        } else {
            self.button(Rect::new(middle - 50.0, y, 100.0, 30.0), start, true, Hit::Timer(Action::Toggle));
        }
    }

    fn paint_arrange(&mut self, a: Rect) {
        self.paint_editor_top(a, "Cards");
        let mut cards = self.arrangement();
        let held = self.moving_card.map(|m| m.0);
        cards.sort_by_key(|t| Some(*t) == held); // the held one is drawn over the others
        for tab in cards {
            let (glyph, name) = match tab {
                Tab::Media => ('\u{E8D6}', "Song"),
                Tab::Clock => ('\u{E823}', "Clock"),
                Tab::Timer => ('\u{E916}', "Timer"),
                Tab::Calendar => ('\u{E787}', "Calendar"),
                Tab::Weather => ('\u{E706}', "Weather"),
                Tab::Mixer => ('\u{E9E9}', "Mixer"),
                Tab::System => ('\u{E9D9}', "System"),
                Tab::Call => continue, // never in the list
            };
            let shown = self.settings.cards.contains(&tab);
            let r = Rect::new(self.tiles[tab as usize], a.y + 56.0, 46.0, 58.0);
            let strength = if Some(tab) == held { 0.34 } else if self.hovered(r) { 0.24 } else { 0.14 };
            self.canvas.fill(r, 12.0, Paint::Ink(if shown { strength } else { strength * 0.4 }));
            let color = if shown { INK } else { DIM };
            self.canvas.icon(glyph, Rect { h: 36.0, y: r.y + 3.0, ..r }, 18.0, color);
            self.canvas.label(name, Rect { y: r.y + 36.0, h: 16.0, ..r }, 10.0, false, Align::Center, color);
            self.hits.push((r, Hit::Tile(tab)));
            if Some(tab) == held || shown && self.settings.cards.len() == 1 {
                continue;
            }
            let button = Rect::new(r.x + 12.0, a.y + 121.0, 22.0, 22.0);
            let strength = if self.hovered(button) { 0.34 } else if shown { 0.0 } else { 0.18 };
            self.canvas.fill(button, 11.0, Paint::Ink(strength));
            self.canvas.icon(if shown { '\u{E711}' } else { '\u{E710}' }, button, 9.0, INK);
            self.hits.push((button, Hit::ToggleCard(tab)));
        }
        let help = Rect::new(a.x + 20.0, a.y + 152.0, a.w - 40.0, 20.0);
        self.canvas.label("Drag a card to move it. Hidden cards come back with +.", help, 12.0, false, Align::Center, DIM);
    }

    fn paint_mixer(&mut self, a: Rect, shared: &Shared) {
        const ROWS: usize = 5;
        const H: f32 = 26.0;
        let Some(apps) = &shared.apps else { return }; // arrives a moment after the card opens
        let row = |i: usize| Rect::new(a.x + 18.0, a.y + 10.0 + i as f32 * H, a.w - 36.0, H);
        let top = Rect { h: H - 2.0, ..row(0) };
        let output = shared.outputs.iter().find(|o| o.current).map_or("No sound output", |o| &o.name);
        self.canvas.fill(top, 9.0, Paint::Ink(if self.hovered(top) { 0.2 } else { 0.1 }));
        self.canvas.icon('\u{E7F5}', Rect::new(top.x + 4.0, top.y, 18.0, top.h), 13.0, INK);
        self.canvas.label(output, Rect::new(top.x + 32.0, top.y, top.w - 64.0, top.h), 12.0, true, Align::Left, INK);
        let arrow = if self.choosing_output { '\u{E70E}' } else { '\u{E70D}' };
        self.canvas.icon(arrow, Rect::new(top.x + top.w - 28.0, top.y, 24.0, top.h), 10.0, INK);
        self.hits.push((top, Hit::Outputs));

        let count = if self.choosing_output { shared.outputs.len() } else { apps.len() };
        // With too many the last row turns the page.
        let size = if count > ROWS { ROWS - 1 } else { ROWS };
        let pages = count.div_ceil(size).max(1);
        let page = self.mixer_page % pages;
        if pages > 1 {
            let more = Rect::new(a.x + a.w / 2.0 - 60.0, row(ROWS).y + 2.0, 120.0, 20.0);
            self.canvas.fill(more, 10.0, Paint::Ink(if self.hovered(more) { 0.24 } else { 0.14 }));
            self.canvas.label(&format!("More ({}/{pages})", page + 1), more, 11.0, true, Align::Center, INK);
            self.hits.push((more, Hit::MoreApps));
        }
        if self.choosing_output {
            for (place, (i, output)) in shared.outputs.iter().enumerate().skip(page * size).take(size).enumerate() {
                let r = row(place + 1);
                if self.hovered(r) {
                    self.canvas.fill(r, 8.0, Paint::Ink(0.12));
                }
                if output.current {
                    self.canvas.icon('\u{E73E}', Rect::new(r.x + 4.0, r.y, 18.0, H), 12.0, INK);
                }
                let name = Rect::new(r.x + 32.0, r.y, r.w - 44.0, H);
                self.canvas.label(&output.name, name, 12.5, output.current, Align::Left, INK);
                self.hits.push((r, Hit::Output(i)));
            }
            return;
        }
        if apps.is_empty() {
            let r = Rect::new(a.x + 20.0, a.y + 84.0, a.w - 40.0, 24.0);
            return self.canvas.label("No app has sound open.", r, 13.0, false, Align::Center, DIM);
        }
        for (place, (i, app)) in apps.iter().enumerate().skip(page * size).take(size).enumerate() {
            let r = row(place + 1);
            let icon = Rect::new(r.x + 4.0, r.y + 4.0, 18.0, 18.0);
            let drawn = app.icon.as_ref().is_some_and(|image| self.canvas.picture(image, icon, icon, 3.0).is_ok());
            if !drawn {
                self.canvas.icon('\u{E7F4}', icon, 15.0, INK);
            }
            self.canvas.label(&app.name, Rect::new(r.x + 32.0, r.y, 100.0, H), 12.5, false, Align::Left, INK);

            self.paint_volume(i, app, Rect::new(r.x + 144.0, r.y, 118.0, H));
        }
    }

    /// Slider, percentage and mute button of one app. `r` is the slider's place.
    fn paint_volume(&mut self, i: usize, app: &AppVolume, r: Rect) {
        let middle = r.y + r.h / 2.0;
        let color = if app.muted { DIM } else { INK };
        let held = self.sliding.as_ref().is_some_and(|s| s.0 == app.id);
        let wide = Rect { x: r.x - GRAB_EDGE, w: r.w + 2.0 * GRAB_EDGE, ..r };
        self.canvas.bar(Rect::new(r.x, middle - 2.5, r.w, 5.0), app.level, color, Paint::Ink(0.2));
        let knob = if held || self.hovered(wide) { 7.0 } else { 5.5 };
        let x = r.x + r.w * app.level;
        self.canvas.fill(Rect::new(x - knob, middle - knob, knob * 2.0, knob * 2.0), knob, INK);
        self.hits.push((wide, Hit::Level(i)));

        let end = r.x + r.w;
        self.canvas.label(&percent_text(app.level), Rect { x: end + 6.0, w: 40.0, ..r }, 12.0, true, Align::Right, color);
        let mute = Rect::new(end + 54.0, middle - 12.0, 24.0, 24.0);
        self.canvas.fill(mute, 12.0, Paint::Ink(if self.hovered(mute) { 0.2 } else { 0.0 }));
        self.canvas.icon(if app.muted { '\u{E74F}' } else { '\u{E767}' }, mute, 13.0, color);
        self.hits.push((mute, Hit::Mute(i)));
    }

    fn paint_call(&mut self, a: Rect, shared: &Shared) {
        let Some(call) = &shared.call else { return }; // it ended while the card was open
        let icon = Rect::new(a.x + 22.0, a.y + 16.0, 34.0, 34.0);
        let drawn = call.icon.as_ref().is_some_and(|image| self.canvas.picture(image, icon, icon, 8.0).is_ok());
        if !drawn {
            self.canvas.icon('\u{E717}', icon, 22.0, INK);
        }
        let name = Rect::new(a.x + 68.0, a.y + 14.0, a.w - 170.0, 20.0);
        self.canvas.label(&call.name, name, 15.0, true, Align::Left, INK);
        let text = if call.muted { "Microphone muted in Windows" } else { "In a call" };
        self.canvas.label(text, Rect { y: name.y + 20.0, ..name }, 12.0, false, Align::Left, DIM);
        self.button(Rect::new(a.x + a.w - 88.0, a.y + 20.0, 68.0, 26.0), "Open", false, Hit::OpenCall);

        let mute = Rect::new(a.x + 20.0, a.y + 66.0, 38.0, 38.0);
        let strength = if call.muted { 0.3 } else { 0.14 } + if self.hovered(mute) { 0.1 } else { 0.0 };
        self.canvas.fill(mute, 19.0, Paint::Ink(strength));
        self.canvas.icon(if call.muted { '\u{F781}' } else { '\u{E720}' }, mute, 17.0, INK);
        self.hits.push((mute, Hit::MuteMicrophone));
        let (left, width) = (a.x + 74.0, a.w - 94.0);
        let step = width / shared.levels.len() as f32;
        for (i, level) in shared.levels.iter().enumerate() {
            let h = if call.muted { 4.0 } else { 4.0 + level * 32.0 };
            let bar = Rect::new(left + i as f32 * step, mute.y + 19.0 - h / 2.0, 4.0, h);
            self.canvas.fill(bar, 2.0, if call.muted { Paint::Ink(0.28) } else { INK });
        }

        let row = Rect::new(a.x + 20.0, a.y + 122.0, a.w - 40.0, 30.0);
        let app = shared.apps.iter().flatten().enumerate().find(|(_, app)| app.id == call.app);
        if let Some((i, app)) = app {
            self.canvas.label("Volume", Rect { w: 60.0, ..row }, 12.5, false, Align::Left, INK);
            self.paint_volume(i, app, Rect { x: row.x + 62.0, w: row.w - 62.0 - 78.0, ..row });
        }
    }

    /// The gradient editor: the island itself is the preview.
    fn paint_gradient(&mut self, a: Rect) {
        self.paint_editor_top(a, "Gradient");
        let colors = self.settings.gradient.clone();
        let last = (colors.len() - 1) as f32;
        let center = |i: f32| a.x + 50.0 + (a.w - 100.0) * i / last;
        for (i, &color) in colors.iter().enumerate() {
            let x = center(i as f32);
            let swatch = Rect::new(x - 19.0, a.y + 68.0, 38.0, 38.0);
            let ring = Rect::new(swatch.x - 2.5, swatch.y - 2.5, 43.0, 43.0);
            self.canvas.fill(ring, 21.5, Paint::Ink(if self.hovered(swatch) { 1.0 } else { 0.6 }));
            self.canvas.fill(swatch, 19.0, rgb(color));
            self.hits.push((swatch, Hit::Swatch(i)));
            if colors.len() > 2 {
                let remove = Rect::new(x - 11.0, a.y + 113.0, 22.0, 22.0);
                self.canvas.fill(remove, 11.0, Paint::Ink(if self.hovered(remove) { 0.24 } else { 0.0 }));
                self.canvas.icon('\u{E711}', remove, 9.0, INK);
                self.hits.push((remove, Hit::RemoveColor(i)));
            }
            if i + 1 < colors.len() && colors.len() < MAX_COLORS {
                let add = Rect::new(center(i as f32 + 0.5) - 12.0, a.y + 75.0, 24.0, 24.0);
                self.canvas.fill(add, 12.0, Paint::Ink(if self.hovered(add) { 0.34 } else { 0.18 }));
                self.canvas.icon('\u{E710}', add, 10.0, INK);
                self.hits.push((add, Hit::AddColor(i)));
            }
        }
        let help = if colors.len() < MAX_COLORS { "Click a color to change it, or + to add one in between." } else { "Click a color to change it." };
        self.canvas.label(help, Rect::new(a.x + 20.0, a.y + 146.0, a.w - 40.0, 20.0), 12.0, false, Align::Center, DIM);
    }

    fn paint_search(&mut self, a: Rect, shared: &Shared) {
        let Some(search) = &self.search else { return };
        let field = Rect::new(a.x + 16.0, a.y + 14.0, a.w - 32.0, 32.0);
        self.canvas.fill(field, 10.0, Paint::Ink(0.12));
        self.canvas.icon('\u{E721}', Rect::new(field.x + 6.0, field.y, 24.0, field.h), 13.0, DIM);
        let text = Rect::new(field.x + 34.0, field.y, field.w - 44.0, field.h);
        if search.query.is_empty() {
            self.canvas.label("|  City, or city, country", text, 13.5, false, Align::Left, DIM);
        } else {
            self.canvas.label(&format!("{}|", search.query), text, 13.5, false, Align::Left, INK);
        }

        let note = Rect::new(a.x + 20.0, a.y + 92.0, a.w - 40.0, 24.0);
        let message = match shared.found.as_ref().filter(|f| f.query == search.query) {
            _ if search.query.trim().len() < 2 => "Type, then pick your city. Esc cancels.",
            None => "Searching...",
            Some(f) if f.places.is_none() => "Can't reach the city search. Check your connection.",
            Some(f) if f.places.as_ref().is_some_and(|p| p.is_empty()) => "No city found. Check the spelling.",
            Some(_) => "",
        };
        if !message.is_empty() {
            return self.canvas.label(message, note, 13.0, false, Align::Center, DIM);
        }
        let places = self.found_places(shared).cloned().unwrap_or_default();
        for (i, place) in places.iter().enumerate() {
            let r = Rect::new(field.x, a.y + 52.0 + i as f32 * 28.0, field.w, 27.0);
            if self.hovered(r) {
                self.canvas.fill(r, 8.0, Paint::Ink(0.12));
            }
            let text = Rect::new(r.x + 12.0, r.y, r.w - 24.0, r.h);
            self.canvas.label(&place.name, text, 13.0, false, Align::Left, INK);
            self.hits.push((r, Hit::Place(i)));
        }
    }

    fn paint_system(&self, a: Rect, shared: &Shared) {
        let mut rows = vec![("CPU", shared.cpu, INK), ("GPU", shared.gpu, INK), ("Memory", shared.memory, INK)];
        if let Some((percent, charging)) = shared.battery {
            let name = if charging { "Charging" } else { "Battery" };
            rows.push((name, percent as f32 / 100.0, battery_color(percent, charging, INK)));
        }
        let h = (a.h - 32.0) / (rows.len() + 1) as f32;
        let row = |i: usize| Rect::new(a.x + 26.0, a.y + 10.0 + i as f32 * h, a.w - 52.0, h);
        for (i, (name, value, color)) in rows.iter().enumerate() {
            let r = row(i);
            self.canvas.label(name, r, 13.0, false, Align::Left, DIM);
            self.canvas.bar(Rect::new(r.x + 82.0, r.y + h / 2.0 - 3.0, r.w - 134.0, 6.0), *value, *color, Paint::Ink(0.2));
            self.canvas.label(&percent_text(*value), r, 13.0, true, Align::Right, INK);
        }
        let r = row(rows.len());
        self.canvas.label("Network", r, 13.0, false, Align::Left, DIM);
        for (x, arrow, bytes) in [(82.0, '\u{E74B}', shared.download), (206.0, '\u{E74A}', shared.upload)] {
            self.canvas.icon(arrow, Rect::new(r.x + x, r.y, 14.0, h), 11.0, DIM);
            let text = Rect::new(r.x + x + 20.0, r.y, 100.0, h);
            self.canvas.label(&speed_text(bytes), text, 13.0, true, Align::Left, INK);
        }
    }

    pub fn paint_tabs(&mut self, a: Rect, current: Tab, shared: &Shared) {
        let tabs = self.tabs(shared);
        for (i, tab) in tabs.iter().enumerate() {
            let x = a.x + a.w / 2.0 + (i as f32 - (tabs.len() - 1) as f32 / 2.0) * 14.0;
            let y = a.y + CARD.1 - 15.0;
            let color = if *tab == current { INK } else { Paint::Ink(0.28) };
            self.canvas.fill(Rect::new(x - 2.5, y, 5.0, 5.0), 2.5, color);
            self.hits.push((Rect::new(x - 7.0, y - 5.0, 14.0, 16.0), Hit::Tab(*tab)));
        }
    }

    fn paint_toast(&mut self, a: Rect, toast: &Toast) {
        let c = &self.canvas;
        let icon = Rect::new(a.x + 12.0, a.y, 24.0, a.h);
        let inner = Rect::new(a.x + 44.0, a.y, a.w - 62.0, a.h);
        match toast {
            Toast::Volume { level, muted } => {
                let (glyph, color) = if *muted { ('\u{E74F}', DIM) } else { ('\u{E767}', INK) };
                c.icon(glyph, icon, 16.0, color);
                let bar = Rect::new(inner.x, a.y + a.h / 2.0 - 3.0, inner.w - 46.0, 6.0);
                c.bar(bar, *level, color, Paint::Ink(0.2));
                c.label(&percent_text(*level), inner, 13.0, true, Align::Right, color);
            }
            Toast::Battery { percent, charging } => {
                let color = battery_color(*percent, *charging, INK);
                c.icon(if *charging { '\u{E945}' } else { '\u{E850}' }, icon, 16.0, color);
                let text = match (charging, percent) {
                    (true, _) => "Charging",
                    (false, 0..=20) => "Low battery",
                    _ => "On battery",
                };
                c.label(text, inner, 13.0, true, Align::Left, INK);
                c.label(&format!("{percent}%"), inner, 13.0, true, Align::Right, INK);
            }
            Toast::Lock { name, on } => {
                let color = if *on { GREEN.into() } else { DIM };
                c.icon('\u{E72E}', icon, 15.0, color);
                c.label(name, inner, 13.0, true, Align::Left, INK);
                c.label(if *on { "On" } else { "Off" }, inner, 13.0, true, Align::Right, if *on { INK } else { DIM });
            }
            Toast::Copied(text) => {
                c.icon('\u{E8C8}', icon, 15.0, GREEN);
                c.label(text, inner, 13.0, false, Align::Left, INK);
            }
            Toast::Notice { app, title, body, .. } => self.paint_notice(a, '\u{EA8F}', app, title, body),
            Toast::TimeUp(minutes) => {
                let length = format!("{minutes} min timer finished");
                self.paint_notice(a, '\u{E916}', "Timer", "Time's up", &length);
            }
        }
    }

    /// A click opens the app; the cross only closes it.
    fn paint_notice(&mut self, a: Rect, glyph: char, app: &str, title: &str, body: &str) {
        let close = Rect::new(a.x + a.w - 44.0, a.y + 25.0, 26.0, 26.0);
        let c = &self.canvas;
        let badge = Rect::new(a.x + 16.0, a.y + 18.0, 40.0, 40.0);
        c.fill(badge, 12.0, Paint::Ink(0.2));
        c.icon(glyph, badge, 18.0, INK);
        let line = Rect::new(a.x + 68.0, a.y + 10.0, a.w - 118.0, 18.0);
        c.label(app, line, 11.0, false, Align::Left, DIM);
        c.label(title, Rect { y: line.y + 18.0, ..line }, 13.5, true, Align::Left, INK);
        c.label(body, Rect { y: line.y + 37.0, ..line }, 12.5, false, Align::Left, DIM);
        c.fill(close, 13.0, Paint::Ink(if self.hovered(close) { 0.28 } else { 0.0 }));
        c.icon('\u{E711}', close, 10.0, if self.hovered(close) { INK } else { DIM });
        self.hits.push((close, Hit::DismissNotice)); // first, so it wins over the whole
        self.hits.push((a, Hit::OpenNotice));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn players_fit_before_the_buttons() {
        for count in 2..8 {
            let places = player_places(18.0, count, Some(1));
            let (x, size) = places[count - 1];
            assert!(x + size <= 108.0, "{count} players"); // where the "previous" button starts
            assert!(places.iter().enumerate().all(|(i, p)| i == 1 || p.1 < places[1].1));
            assert!(places.windows(2).all(|p| p[0].0 + p[0].1 < p[1].0), "no overlap");
        }
    }

    #[test]
    fn wave_starts_and_ends_on_the_line() {
        for phase in [0.0, 7.0, 19.0] {
            let points = wave(50.0, 200.0, 10.0, 1.0, phase);
            assert_eq!((points[0], *points.last().unwrap()), ((50.0, 10.0), (200.0, 10.0)));
            assert!(points.iter().any(|p| p.1 > 12.5) && points.iter().any(|p| p.1 < 7.5));
            assert!(wave(50.0, 200.0, 10.0, 0.0, phase).iter().all(|p| p.1 == 10.0), "paused is straight");
        }
        assert_eq!(wave(50.0, 50.0, 10.0, 1.0, 0.0).len(), 1); // a song that just started
    }
}
