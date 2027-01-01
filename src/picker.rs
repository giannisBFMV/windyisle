//! The colour picker: a dark panel next to the island, modelled on TrayMouse's.
//! The island shows the colour live while it is open.
use std::cell::RefCell;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, Result, w};

use crate::clipboard_text;
use crate::draw::{Align, Canvas, Rect};
use crate::theme::{Color, WHITE, mix, readable_on, rgb, to_rgb};

/// Size of the panel in DIPs, without the shadow around it
pub const PANEL: (f32, f32) = (260.0, 338.0);
const SHADOW: f32 = 20.0;

const fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x: x + SHADOW, y: y + SHADOW, w, h }
}
const SQUARE: Rect = rect(12.0, 12.0, 236.0, 150.0);
const DROPPER: Rect = rect(12.0, 174.0, 32.0, 32.0);
const SWATCH: Rect = rect(54.0, 177.0, 26.0, 26.0);
const HUE: Rect = rect(92.0, 184.0, 156.0, 12.0);
const FIELD: Rect = rect(12.0, 218.0, 236.0, 32.0);
const CANCEL: Rect = rect(12.0, 294.0, 114.0, 32.0);
const SAVE: Rect = rect(134.0, 294.0, 114.0, 32.0);
const PRESETS: [u32; 8] = [0x08080A, 0xF5F5F7, 0x2563EB, 0x7C3AED, 0xDB2777, 0xDC2626, 0xF59E0B, 0x16A34A];

const BACKGROUND: u32 = 0x202020;
const BORDER: u32 = 0x3A3A3A;
const CONTROL: u32 = 0x2D2D2D;
const CONTROL_HOVER: u32 = 0x3A3A3A;

fn preset(i: usize) -> Rect {
    rect(12.0 + i as f32 * (236.0 - 20.0) / (PRESETS.len() - 1) as f32, 262.0, 20.0, 20.0)
}

/// Hue, saturation and value, each 0 to 1
type Hsv = [f32; 3];

fn hsv_to_rgb([h, s, v]: Hsv) -> u32 {
    let channel = |n: f32| {
        let k = (n + h * 6.0) % 6.0;
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    to_rgb([channel(5.0), channel(3.0), channel(1.0), 1.0])
}

/// Greys have no hue, so they keep `hue` and the slider does not jump.
fn rgb_to_hsv(color: u32, hue: f32) -> Hsv {
    let [r, g, b, _] = rgb(color);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    let h = match d {
        0.0 => return [hue, 0.0, max],
        _ if max == r => ((g - b) / d).rem_euclid(6.0),
        _ if max == g => (b - r) / d + 2.0,
        _ => (r - g) / d + 4.0,
    };
    [h / 6.0, d / max, max]
}

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    Square,
    Hue,
}

enum Action {
    Nothing,
    Dropper,
    /// Close, and keep the colour or not
    Finish(bool),
}

/// The panel's contents, without its window.
struct Panel {
    hsv: Hsv,
    /// The hex code while it is being typed, without the #
    typed: Option<String>,
    drag: Option<Drag>,
    cursor: (f32, f32),
    dropping: bool,
    /// Whether leaving without Save or Cancel keeps the colour
    touched: bool,
}

impl Panel {
    fn new(color: u32, touched: bool) -> Self {
        Self { hsv: rgb_to_hsv(color, 0.0), typed: None, drag: None, cursor: (-1.0, -1.0), dropping: false, touched }
    }

    fn color(&self) -> u32 {
        hsv_to_rgb(self.hsv)
    }

    fn set(&mut self, color: u32) {
        self.hsv = rgb_to_hsv(color, self.hsv[0]);
        self.touched = true;
    }

    fn press(&mut self) -> Action {
        let (x, y) = self.cursor;
        let wide = Rect { y: HUE.y - 8.0, h: HUE.h + 16.0, ..HUE };
        if CANCEL.contains(x, y) {
            return Action::Finish(false);
        }
        if SAVE.contains(x, y) {
            self.commit();
            return Action::Finish(true);
        }
        self.typed = None;
        if DROPPER.contains(x, y) {
            return Action::Dropper;
        } else if FIELD.contains(x, y) {
            self.typed = Some(String::new());
        } else if SQUARE.contains(x, y) {
            self.drag = Some(Drag::Square);
        } else if wide.contains(x, y) {
            self.drag = Some(Drag::Hue);
        } else if let Some(i) = (0..PRESETS.len()).find(|&i| preset(i).contains(x, y)) {
            self.set(PRESETS[i]);
        }
        self.follow();
        Action::Nothing
    }

    /// Moves what is being dragged to the pointer.
    fn follow(&mut self) {
        let along = |r: Rect, inset: f32| ((self.cursor.0 - r.x - inset) / (r.w - 2.0 * inset)).clamp(0.0, 1.0);
        match self.drag {
            Some(Drag::Square) => {
                self.hsv[1] = along(SQUARE, 0.0);
                self.hsv[2] = 1.0 - ((self.cursor.1 - SQUARE.y) / SQUARE.h).clamp(0.0, 1.0);
            }
            Some(Drag::Hue) => self.hsv[0] = along(HUE, HUE.h / 2.0),
            None => return,
        }
        self.touched = true;
    }

    fn key(&mut self, c: char) -> Action {
        match c {
            '\u{1b}' => return Action::Finish(false),
            '\r' => {
                self.commit();
                return Action::Finish(true);
            }
            '\u{8}' => {
                let mut text = self.typed.take().unwrap_or_else(|| format!("{:06X}", self.color()));
                text.pop();
                self.typed = Some(text);
            }
            c if c.is_ascii_hexdigit() => {
                let text = self.typed.get_or_insert_default();
                if text.len() == 6 {
                    text.clear();
                }
                text.push(c.to_ascii_uppercase());
                if text.len() == 6 {
                    self.commit();
                }
            }
            _ => {}
        }
        Action::Nothing
    }

    /// Takes over a typed code; three digits are short for six, as on the web. Half-typed ones are ignored.
    fn commit(&mut self) {
        let Some(text) = &self.typed else { return };
        let full = match text.len() {
            3 => text.chars().flat_map(|c| [c, c]).collect(),
            _ => text.clone(),
        };
        if let (6, Ok(color)) = (full.len(), u32::from_str_radix(&full, 16)) {
            self.set(color);
        }
    }

    fn paint(&self, c: &Canvas) -> Result<()> {
        let hovered = |r: Rect| r.contains(self.cursor.0, self.cursor.1);
        let color = rgb(self.color());
        let panel = rect(0.0, 0.0, PANEL.0, PANEL.1);
        let grow = |r: Rect, by: f32| Rect::new(r.x - by, r.y - by, r.w + 2.0 * by, r.h + 2.0 * by);
        for i in 0..8 {
            let by = i as f32 * 2.0;
            c.fill(Rect { y: panel.y - by + 4.0, ..grow(panel, by) }, 10.0 + by, [0.0, 0.0, 0.0, 0.035]);
        }
        c.fill(panel, 10.0, rgb(BORDER));
        c.fill(grow(panel, -1.0), 9.0, rgb(BACKGROUND));

        let handle = |x: f32, y: f32, color: Color| {
            let ring = Rect::new(x - 8.0, y - 8.0, 16.0, 16.0);
            c.fill(grow(ring, 1.0), 9.0, [0.0, 0.0, 0.0, 0.35]);
            c.fill(ring, 8.0, WHITE);
            c.fill(grow(ring, -2.0), 6.0, color);
        };
        let [h, s, v] = self.hsv;
        let hue = rgb(hsv_to_rgb([h, 1.0, 1.0]));
        c.fill(SQUARE, 6.0, hue);
        c.gradient(SQUARE, 6.0, false, &[WHITE, [1.0, 1.0, 1.0, 0.0]])?;
        c.gradient(SQUARE, 6.0, true, &[[0.0; 4], [0.0, 0.0, 0.0, 1.0]])?;
        handle(SQUARE.x + s * SQUARE.w, SQUARE.y + (1.0 - v) * SQUARE.h, color);

        c.fill(DROPPER, 6.0, rgb(if self.dropping || hovered(DROPPER) { CONTROL_HOVER } else { CONTROL }));
        c.icon('\u{EF3C}', DROPPER, 15.0, if self.dropping { rgb(0x60CDFF) } else { WHITE });
        c.fill(grow(SWATCH, 1.0), 14.0, rgb(0x606060));
        c.fill(SWATCH, 13.0, color);

        let rainbow: Vec<Color> = (0..=6).map(|i| rgb(hsv_to_rgb([i as f32 / 6.0, 1.0, 1.0]))).collect();
        let inset = HUE.h / 2.0;
        c.fill(HUE, inset, rainbow[0]);
        c.gradient(Rect::new(HUE.x + inset, HUE.y, HUE.w - HUE.h, HUE.h), 0.0, false, &rainbow)?;
        handle(HUE.x + inset + h * (HUE.w - HUE.h), HUE.y + inset, hue);

        let typing = self.typed.is_some();
        c.fill(FIELD, 6.0, rgb(if typing { 0x60CDFF } else if hovered(FIELD) { 0x606060 } else { 0x464646 }));
        c.fill(grow(FIELD, -1.0), 5.0, rgb(CONTROL));
        let text = self.typed.as_ref().map_or_else(|| format!("#{:06X}", self.color()), |t| format!("#{t}|"));
        c.label(&text, FIELD, 14.0, false, Align::Center, WHITE);

        for (i, &preset_color) in PRESETS.iter().enumerate() {
            let (r, picked) = (preset(i), preset_color == self.color());
            if picked || hovered(r) {
                c.fill(grow(r, 3.0), 13.0, if picked { WHITE } else { rgb(0x6E6E6E) });
                c.fill(grow(r, 1.5), 11.5, rgb(BACKGROUND));
            }
            c.fill(grow(r, 0.5), 10.5, rgb(0x505050)); // keeps the dark ones visible
            c.fill(r, 10.0, rgb(preset_color));
        }

        c.fill(CANCEL, 6.0, rgb(if hovered(CANCEL) { CONTROL_HOVER } else { CONTROL }));
        c.label("Cancel", CANCEL, 13.0, false, Align::Center, WHITE);
        let save = if hovered(SAVE) { mix(color, WHITE, 0.15) } else { color };
        c.fill(SAVE, 6.0, rgb(0x505050));
        c.fill(grow(SAVE, -1.0), 5.0, save);
        c.label("Save", SAVE, 13.0, true, Align::Center, readable_on(save));
        Ok(())
    }
}

enum Event {
    /// Physical pixels from the clicked window's corner
    Press(i32, i32),
    Release,
    Character(char),
    Deactivated,
}

thread_local! {
    static EVENTS: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) };
}

pub struct Picker {
    window: HWND,
    /// Covers every screen while the eyedropper is on, so its click reaches no other app
    cover: HWND,
    corner: POINT,
    scale: f32,
    canvas: Canvas,
    panel: Panel,
    before_dropping: Hsv,
    drawn: bool,
}

impl Picker {
    /// `x` and `y` are the panel's corner in physical pixels.
    pub fn open(owner: HWND, color: u32, touched: bool, x: i32, y: i32, scale: f32) -> Result<Self> {
        let canvas = Canvas::new()?;
        let window = unsafe {
            register(w!("WindyisleColorPicker"), IDC_ARROW)?;
            register(w!("WindyisleEyedropper"), IDC_CROSS)?;
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW, w!("WindyisleColorPicker"), w!("Color"),
                WS_POPUP, 0, 0, 0, 0, owner, None, GetModuleHandleW(None)?, None,
            )?
        };
        let margin = (SHADOW * scale).round() as i32;
        let mut picker = Self {
            window, cover: HWND::default(), corner: POINT { x: x - margin, y: y - margin }, scale, canvas,
            panel: Panel::new(color, touched), before_dropping: [0.0; 3], drawn: false,
        };
        picker.draw();
        unsafe {
            let _ = ShowWindow(window, SW_SHOW);
            let _ = SetForegroundWindow(window);
        }
        EVENTS.take(); // left over from an earlier picker
        Ok(picker)
    }

    pub fn color(&self) -> u32 {
        self.panel.color()
    }

    pub fn touched(&self) -> bool {
        self.panel.touched
    }

    /// Handles input and redraws. Once finished, returns whether to keep the colour.
    pub fn step(&mut self) -> Option<bool> {
        let mut pointer = POINT::default();
        let _ = unsafe { GetCursorPos(&mut pointer) };
        if self.panel.dropping {
            self.panel.hsv = rgb_to_hsv(screen_color(pointer), self.panel.hsv[0]);
            self.drawn = false;
        } else {
            self.point(pointer.x - self.corner.x, pointer.y - self.corner.y);
        }
        for event in EVENTS.take() {
            let action = match event {
                Event::Press(x, y) if self.panel.dropping => {
                    let mut spot = POINT { x, y };
                    let _ = unsafe { ClientToScreen(self.cover, &mut spot) };
                    self.stop_dropping();
                    let _ = unsafe { DwmFlush() }; // the cover tints the screen very slightly until it is gone
                    let _ = unsafe { DwmFlush() };
                    self.panel.set(screen_color(spot));
                    Action::Nothing
                }
                Event::Press(x, y) => {
                    self.point(x, y);
                    self.panel.press()
                }
                Event::Release => {
                    self.panel.drag = None;
                    Action::Nothing
                }
                Event::Character('\u{1b}') if self.panel.dropping => {
                    self.stop_dropping();
                    self.panel.hsv = self.before_dropping;
                    Action::Nothing
                }
                Event::Character('\u{16}') => {
                    let pasted = clipboard_text(self.window).unwrap_or_default();
                    self.panel.typed = Some(String::new());
                    pasted.chars().filter(|c| c.is_ascii_hexdigit()).take(6).for_each(|c| drop(self.panel.key(c)));
                    Action::Nothing
                }
                Event::Character(c) => self.panel.key(c),
                Event::Deactivated => Action::Finish(self.panel.touched && !self.panel.dropping),
            };
            self.drawn = false;
            match action {
                Action::Nothing => {}
                Action::Dropper => self.start_dropping(),
                Action::Finish(keep) => return Some(keep),
            }
        }
        if !self.drawn {
            self.draw();
        }
        None
    }

    fn point(&mut self, x: i32, y: i32) {
        let cursor = (x as f32 / self.scale, y as f32 / self.scale);
        if cursor != self.panel.cursor {
            self.panel.cursor = cursor;
            self.panel.follow();
            self.drawn = false;
        }
    }

    fn start_dropping(&mut self) {
        unsafe {
            let (x, y) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
            let (width, height) = (GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN));
            let Ok(module) = GetModuleHandleW(None) else { return };
            let Ok(cover) = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("WindyisleEyedropper"),
                None, WS_POPUP, x, y, width, height, self.window, None, module, None,
            ) else { return };
            // Fully transparent windows let clicks through, so this one is 1/255 opaque.
            let _ = SetLayeredWindowAttributes(cover, COLORREF(0), 1, LWA_ALPHA);
            let _ = ShowWindow(cover, SW_SHOWNOACTIVATE);
            self.cover = cover;
        }
        self.before_dropping = self.panel.hsv;
        self.panel.dropping = true;
    }

    fn stop_dropping(&mut self) {
        let _ = unsafe { DestroyWindow(std::mem::take(&mut self.cover)) };
        self.panel.dropping = false;
    }

    fn draw(&mut self) {
        let px = |dips: f32| ((dips + 2.0 * SHADOW) * self.scale).ceil() as i32;
        let drawn = self.canvas.begin(px(PANEL.0), px(PANEL.1), self.scale).and_then(|_| {
            let painted = self.panel.paint(&self.canvas);
            self.canvas.present(self.window, self.corner.x, self.corner.y).and(painted)
        });
        self.drawn = drawn.is_ok(); // a failed frame is drawn again on the next step
    }
}

impl Drop for Picker {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.window) }; // and the cover it owns
    }
}

fn register(name: PCWSTR, cursor: PCWSTR) -> Result<()> {
    unsafe {
        // Fails harmlessly when an earlier picker registered it.
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: GetModuleHandleW(None)?.into(),
            hCursor: LoadCursorW(None, cursor)?,
            lpszClassName: name,
            ..Default::default()
        });
    }
    Ok(())
}

fn screen_color(p: POINT) -> u32 {
    let color = unsafe {
        let screen = GetDC(None);
        let color = GetPixel(screen, p.x, p.y);
        ReleaseDC(None, screen);
        color.0
    };
    (color & 0xFF) << 16 | color & 0xFF00 | color >> 16 & 0xFF // Win32 stores 0xBBGGRR
}

extern "system" fn window_proc(window: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let event = match message {
        WM_LBUTTONDOWN => {
            unsafe { SetCapture(window) }; // keeps a drag going outside the panel
            Event::Press(lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32)
        }
        WM_LBUTTONUP => {
            let _ = unsafe { ReleaseCapture() };
            Event::Release
        }
        WM_CHAR => Event::Character(char::from_u32(wp.0 as u32).unwrap_or('\0')),
        WM_ACTIVATE if wp.0 & 0xFFFF == WA_INACTIVE as usize => Event::Deactivated,
        _ => return unsafe { DefWindowProcW(window, message, wp, lp) },
    };
    EVENTS.with_borrow_mut(|queue| queue.push(event));
    LRESULT(0)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    #[test]
    fn colors_survive_the_sliders() {
        for color in PRESETS.into_iter().chain([0, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0x123456, 0xFF0001, 0x808080]) {
            assert_eq!(hsv_to_rgb(rgb_to_hsv(color, 0.3)), color, "{color:06x}");
        }
        assert_eq!(rgb_to_hsv(0x808080, 0.3)[0], 0.3, "grey keeps the hue");
    }

    #[test]
    fn mouse_and_keyboard_change_the_color() {
        let mut p = Panel::new(0x2563EB, false);
        let press = |p: &mut Panel, x: f32, y: f32| {
            p.cursor = (x, y);
            p.press()
        };
        press(&mut p, SQUARE.x + SQUARE.w - 0.1, SQUARE.y);
        press(&mut p, HUE.x + 1.0, HUE.y + 5.0);
        assert_eq!((p.color() >> 16, p.touched), (0xFF, true));
        p.cursor = (-500.0, 900.0); // dragging past the end stops at the end
        p.follow();
        assert_eq!(p.hsv[0], 0.0);
        p.drag = None;

        let typing = |p: &mut Panel, text: &str| text.chars().for_each(|c| drop(p.key(c)));
        typing(&mut p, "#12ab");
        assert_ne!(p.color(), 0x12AB00, "half a code changes nothing");
        typing(&mut p, "ef");
        assert_eq!(p.color(), 0x12ABEF);
        typing(&mut p, "0f8");
        assert!(matches!(p.key('\r'), Action::Finish(true)));
        assert_eq!(p.color(), 0x00FF88);

        let middle = |r: Rect| (r.x + r.w / 2.0, r.y + r.h / 2.0);
        let (x, y) = middle(preset(4));
        press(&mut p, x, y);
        assert_eq!(p.color(), PRESETS[4]);
        assert!(matches!(press(&mut p, middle(CANCEL).0, middle(CANCEL).1), Action::Finish(false)));
        assert!(matches!(press(&mut p, middle(DROPPER).0, middle(DROPPER).1), Action::Dropper));
        assert!(matches!(p.key('\u{1b}'), Action::Finish(false)));
    }

    #[test]
    #[ignore = "writes picker.bmp to the temp folder for a visual check"]
    fn render_picker() {
        let (w, h) = (((PANEL.0 + 2.0 * SHADOW) * 1.5) as usize, ((PANEL.1 + 2.0 * SHADOW) * 1.5) as usize);
        let mut sheet = vec![120u8; w * 3 * h * 4];
        let mut canvas = Canvas::new().unwrap();
        for (i, color) in [0x2563EB, 0x08080A, 0xF5F5F7].into_iter().enumerate() {
            let mut panel = Panel::new(color, false);
            if i == 1 {
                (panel.typed, panel.dropping) = (Some("12A".into()), true);
            }
            canvas.begin(w as i32, h as i32, 1.5).unwrap();
            panel.paint(&canvas).unwrap();
            let _ = canvas.present(HWND::default(), 0, 0); // there is no window to present to
            for (y, line) in canvas.pixels().chunks_exact(w * 4).enumerate() {
                let out = &mut sheet[(y * 3 + i) * w * 4..][..w * 4];
                for (out, p) in out.chunks_exact_mut(4).zip(line.chunks_exact(4)) {
                    (0..3).for_each(|c| out[c] = (p[c] as u32 + out[c] as u32 * (255 - p[3] as u32) / 255).min(255) as u8);
                }
            }
        }
        crate::tests::save_bmp("picker.bmp", w * 3, h, &sheet);
    }
}
