//! Reads the colours of whatever the desktop shows right now.
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowRect};
use windows::core::w;

use crate::Monitor;
use crate::theme::{Color, MAX_COLORS, luminance};

/// Left-to-right colours of the desktop on one monitor.
///
/// The desktop window is captured instead of reading the wallpaper file, because animated wallpaper
/// apps draw there themselves and leave Windows with no file. Open windows do not get in the way.
pub fn colors(monitor: &Monitor) -> Option<Vec<Color>> {
    const WHOLE_CONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2); // PW_RENDERFULLCONTENT
    unsafe {
        let desktop = FindWindowW(w!("Progman"), None).ok()?;
        let mut r = RECT::default();
        GetWindowRect(desktop, &mut r).ok()?;
        let (width, height) = (r.right - r.left, r.bottom - r.top);
        if width <= 0 || height <= 0 {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let dc = CreateCompatibleDC(None);
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, None, 0);
        let colors = bitmap.ok().and_then(|bitmap| {
            let old = SelectObject(dc, bitmap);
            let captured = PrintWindow(desktop, dc, WHOLE_CONTENT).as_bool() && GdiFlush().as_bool();
            let pixels = std::slice::from_raw_parts(bits as *const u8, (width * height * 4) as usize);
            // The monitor's place inside the desktop, which spans all of them.
            let left = (monitor.left - r.left).clamp(0, width) as usize;
            let right = (monitor.right - r.left).clamp(0, width) as usize;
            let top = (monitor.top - r.top).clamp(0, height) as usize;
            let bottom = (monitor.bottom - r.top).clamp(0, height) as usize;
            let colors = captured.then(|| columns(pixels, width as usize, left..right, top..bottom)).flatten();
            SelectObject(dc, old);
            let _ = DeleteObject(bitmap);
            colors
        });
        let _ = DeleteDC(dc);
        colors
    }
}

/// One colour per vertical strip: the average of its middle half by brightness, which leaves out
/// desktop icons and text as long as they cover less than a quarter of the strip.
fn columns(bgra: &[u8], width: usize, x: std::ops::Range<usize>, y: std::ops::Range<usize>) -> Option<Vec<Color>> {
    (0..MAX_COLORS)
        .map(|i| {
            let strip = x.start + x.len() * i / MAX_COLORS..x.start + x.len() * (i + 1) / MAX_COLORS;
            let mut pixels: Vec<(f32, Color)> = y
                .clone()
                .step_by(9)
                .flat_map(|y| strip.clone().step_by(9).map(move |x| (y * width + x) * 4))
                .map(|p| {
                    let c = [bgra[p + 2], bgra[p + 1], bgra[p], 255].map(|v| v as f32 / 255.0);
                    (luminance(c), c)
                })
                .collect();
            pixels.sort_by(|a, b| a.0.total_cmp(&b.0));
            let middle = &pixels[pixels.len() / 4..(pixels.len() * 3).div_ceil(4)];
            let sum = middle.iter().fold([0.0; 4], |s: Color, p| std::array::from_fn(|i| s[i] + p.1[i]));
            (!middle.is_empty()).then(|| sum.map(|v| v / middle.len() as f32))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{against_wallpaper, to_rgb};

    #[test]
    fn strips_ignore_icons_and_other_monitors() {
        // 200 x 90, where only x 100..200 is ours: dark to light, with a white icon on the first strip.
        let pixels: Vec<u8> = (0..200 * 90)
            .flat_map(|i| {
                let (x, y) = (i % 200, i / 200);
                let v = if x < 100 { 255 } else if x < 120 && y < 18 { 255 } else { (x - 100) / 20 * 50 };
                [v as u8, v as u8, v as u8, 255]
            })
            .collect();
        let found: Vec<u32> = columns(&pixels, 200, 100..200, 0..90).unwrap().into_iter().map(to_rgb).collect();
        assert_eq!(found, [0x000000, 0x323232, 0x646464, 0x969696, 0xC8C8C8]);
        assert_eq!(columns(&pixels, 200, 0..0, 0..90), None);
    }

    #[test]
    #[ignore = "reads this PC's desktop"]
    fn live_wallpaper() {
        for monitor in crate::list_monitors() {
            let found = colors(&monitor).unwrap();
            let hex = |colors: Vec<u32>| colors.iter().map(|c| format!("#{c:06x}")).collect::<Vec<_>>().join(" ");
            println!("{}: wallpaper {}", monitor.name, hex(found.iter().copied().map(to_rgb).collect()));
            println!("{}: island    {}", monitor.name, hex(against_wallpaper(&found)));
        }
    }
}
