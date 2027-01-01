//! Direct2D painting into a per-pixel-alpha layered window. Units are DIPs.
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Arc;

use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::{ULW_ALPHA, UpdateLayeredWindow};
use windows::core::{PCWSTR, Result, w};
use windows::Foundation::Numerics::Matrix3x2;

use crate::sources::Image;
use crate::theme::{Color, Look, Paint, dim_on, paper_on, readable_on};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Align {
    Left,
    Center,
    Right,
}

pub struct Canvas {
    target: ID2D1DCRenderTarget,
    text: IDWriteFactory,
    /// Keyed by font name pointer, weight, size bits and alignment; building a format is slow.
    formats: RefCell<HashMap<(usize, i32, u32, Align), IDWriteTextFormat>>,
    brush: ID2D1SolidColorBrush,
    /// Keyed by emoji, size bits and scale bits
    emoji: RefCell<HashMap<(&'static str, u32, u32), ID2D1Bitmap>>,
    scale: f32,
    /// Ink, dim and paper over the current background
    inks: Option<[ID2D1LinearGradientBrush; 3]>,
    shift: Cell<f32>,
    dc: HDC,
    bitmap: HBITMAP,
    size: SIZE,
    /// Recently drawn pictures, oldest first.
    images: Vec<(Arc<Image>, ID2D1BitmapBrush)>,
    /// Multiplies every colour; used to fade content in.
    pub opacity: f32,
}

impl Canvas {
    pub fn new() -> Result<Self> {
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let target = factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                // The surface is small and ends up in a GDI bitmap, so software avoids GPU readback.
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: PIXELS,
                ..Default::default()
            })?;
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = target.CreateSolidColorBrush(&D2D1_COLOR_F::default(), None)?;
            Ok(Self {
                brush,
                target,
                text: DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?,
                formats: RefCell::default(),
                emoji: RefCell::default(),
                scale: 1.0,
                inks: None,
                shift: Cell::new(0.0),
                dc: CreateCompatibleDC(None),
                bitmap: HBITMAP::default(),
                size: SIZE::default(),
                images: Vec::new(),
                opacity: 1.0,
            })
        }
    }

    /// Starts a frame. `width` and `height` are physical pixels.
    pub fn begin(&mut self, width: i32, height: i32, scale: f32) -> Result<()> {
        self.scale = scale;
        unsafe {
            if (self.size.cx, self.size.cy) != (width, height) {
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
                let mut bits: *mut c_void = std::ptr::null_mut();
                let new = CreateDIBSection(self.dc, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
                SelectObject(self.dc, new);
                let _ = DeleteObject(self.bitmap);
                self.bitmap = new;
                self.size = SIZE { cx: width, cy: height };
            }
            self.target.BindDC(self.dc, &RECT { left: 0, top: 0, right: width, bottom: height })?;
            self.target.SetDpi(96.0 * scale, 96.0 * scale);
            self.target.BeginDraw();
            self.target.Clear(None);
        }
        Ok(())
    }

    pub fn present(&self, window: HWND, x: i32, y: i32) -> Result<()> {
        unsafe {
            self.target.EndDraw(None, None)?;
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
                ..Default::default()
            };
            UpdateLayeredWindow(
                window, None, Some(&POINT { x, y }), Some(&self.size), self.dc,
                Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA,
            )
        }
    }

    /// The finished frame as premultiplied BGRA rows.
    #[cfg(test)]
    pub fn pixels(&self) -> &[u8] {
        let mut dib = BITMAP::default();
        unsafe {
            GetObjectW(self.bitmap, size_of::<BITMAP>() as i32, Some(&mut dib as *mut _ as *mut c_void));
            std::slice::from_raw_parts(dib.bmBits as *const u8, (dib.bmWidthBytes * dib.bmHeight) as usize)
        }
    }

    pub fn clip(&self, r: Rect) {
        unsafe { self.target.PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) }
    }

    pub fn unclip(&self) {
        unsafe { self.target.PopAxisAlignedClip() }
    }

    fn brush(&self, paint: Paint) -> ID2D1Brush {
        unsafe {
            let (index, alpha) = match paint {
                Paint::Ink(alpha) => (0, alpha),
                Paint::Dim => (1, 1.0),
                Paint::Paper => (2, 1.0),
                Paint::Color([r, g, b, a]) => {
                    self.brush.SetColor(&D2D1_COLOR_F { r, g, b, a: a * self.opacity });
                    return self.brush.clone().into();
                }
            };
            let Some(inks) = &self.inks else { return self.brush.clone().into() }; // before the first `background`
            inks[index].SetOpacity(alpha * self.opacity);
            // Sliding content moves over a background that stays, so undo the slide for the colours.
            inks[index].SetTransform(&Matrix3x2 {
                M11: 1.0, M12: 0.0, M21: 0.0, M22: 1.0, M31: -self.shift.get(), M32: 0.0,
            });
            inks[index].clone().into()
        }
    }

    /// Runs from the corner of `r` to `end`.
    fn ramp(&self, r: Rect, end: (f32, f32), colors: &[Color]) -> Result<ID2D1LinearGradientBrush> {
        let last = (colors.len() - 1) as f32;
        let stops: Vec<_> = colors
            .iter()
            .enumerate()
            .map(|(i, &[r, g, b, a])| D2D1_GRADIENT_STOP { position: i as f32 / last, color: D2D1_COLOR_F { r, g, b, a } })
            .collect();
        unsafe {
            let stops = self.target.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
            let line = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F { x: r.x, y: r.y },
                endPoint: D2D_POINT_2F { x: end.0, y: end.1 },
            };
            self.target.CreateLinearGradientBrush(&line, None, &stops)
        }
    }

    /// Fills the island and prepares text colours that are readable at every point of it.
    pub fn background(&mut self, r: Rect, radius: f32, look: &Look) -> Result<()> {
        const STEPS: usize = 96; // fine enough that the change from white to black text looks sharp
        let end = (r.x + r.w, r.y + r.h * look.slant);
        let ink = |pick: fn(Color) -> Color| {
            let colors: [Color; STEPS] = std::array::from_fn(|i| pick(look.background(i as f32 / (STEPS - 1) as f32)));
            self.ramp(r, end, &colors)
        };
        let inks = [ink(readable_on)?, ink(dim_on)?, ink(paper_on)?];
        let fill = self.ramp(r, end, &look.stops)?;
        self.inks = Some(inks);
        let shape = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
        unsafe {
            fill.SetOpacity(0.98);
            self.target.FillRoundedRectangle(&shape, &fill);
        }
        Ok(())
    }

    /// Evenly spaced colours from left to right, or from top to bottom.
    pub fn gradient(&self, r: Rect, radius: f32, vertical: bool, colors: &[Color]) -> Result<()> {
        let brush = self.ramp(r, if vertical { (r.x, r.y + r.h) } else { (r.x + r.w, r.y) }, colors)?;
        let shape = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
        unsafe { self.target.FillRoundedRectangle(&shape, &brush) }
        Ok(())
    }

    pub fn fill(&self, r: Rect, radius: f32, color: impl Into<Paint>) {
        let shape = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
        unsafe { self.target.FillRoundedRectangle(&shape, &self.brush(color.into())) }
    }

    pub fn outline(&self, r: Rect, radius: f32, color: impl Into<Paint>) {
        let shape = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
        unsafe { self.target.DrawRoundedRectangle(&shape, &self.brush(color.into()), 1.0, None) }
    }

    /// Moves everything drawn from now on sideways.
    pub fn shift(&self, x: f32) {
        self.shift.set(x);
        unsafe { self.target.SetTransform(&Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: 1.0, M31: x, M32: 0.0 }) }
    }

    /// A smooth line through at least two points, with round ends.
    pub fn line(&self, points: &[(f32, f32)], width: f32, color: impl Into<Paint>) -> Result<()> {
        let points: Vec<_> = points.iter().map(|&(x, y)| D2D_POINT_2F { x, y }).collect();
        unsafe {
            let factory = self.target.GetFactory()?;
            let path = factory.CreatePathGeometry()?;
            let sink = path.Open()?;
            sink.BeginFigure(points[0], D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddLines(&points[1..]);
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close()?;
            let round = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                ..Default::default()
            };
            let style = factory.CreateStrokeStyle(&round, None)?;
            self.target.DrawGeometry(&path, &self.brush(color.into()), width, &style);
        }
        Ok(())
    }

    pub fn bar(&self, r: Rect, value: f32, color: impl Into<Paint>, track: impl Into<Paint>) {
        self.fill(r, r.h / 2.0, track);
        let w = r.w * value.clamp(0.0, 1.0);
        if w > 0.0 {
            self.fill(Rect { w, ..r }, (r.h / 2.0).min(w / 2.0), color);
        }
    }

    /// Width of one line of `label` text.
    pub fn measure(&self, s: &str, size: f32, bold: bool) -> f32 {
        let weight = if bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
        let utf16: Vec<u16> = s.encode_utf16().collect();
        let measured = self.format(w!("Segoe UI Variable Text"), weight, size, Align::Left).and_then(|format| unsafe {
            let mut metrics = DWRITE_TEXT_METRICS::default();
            self.text.CreateTextLayout(&utf16, &format, 10_000.0, 100.0)?.GetMetrics(&mut metrics)?;
            Ok(metrics.width)
        });
        measured.unwrap_or(0.0).ceil() + 1.0 // rounding must not trigger the ellipsis
    }

    pub fn label(&self, s: &str, r: Rect, size: f32, bold: bool, align: Align, color: impl Into<Paint>) {
        let weight = if bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
        let _ = self.write(s, w!("Segoe UI Variable Text"), weight, r, size, align, color);
    }

    /// Draws a glyph from the icon font that ships with both Windows 10 and 11.
    pub fn icon(&self, glyph: char, r: Rect, size: f32, color: impl Into<Paint>) {
        let font = w!("Segoe MDL2 Assets");
        let _ = self.write(&glyph.to_string(), font, DWRITE_FONT_WEIGHT_NORMAL, r, size, Align::Center, color);
    }

    fn format(&self, font: PCWSTR, weight: DWRITE_FONT_WEIGHT, size: f32, align: Align) -> Result<IDWriteTextFormat> {
        let key = (font.0 as usize, weight.0, size.to_bits(), align);
        if let Some(format) = self.formats.borrow().get(&key) {
            return Ok(format.clone());
        }
        unsafe {
            let format = self.text.CreateTextFormat(
                font, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!(""),
            )?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            format.SetTextAlignment(match align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            let trimming =
                DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
            format.SetTrimming(&trimming, &self.text.CreateEllipsisTrimmingSign(&format)?)?;
            self.formats.borrow_mut().insert(key, format.clone());
            Ok(format)
        }
    }

    /// Draws a colour emoji in the middle of `r`. Emoji are slow to rasterise and ignore the brush's
    /// opacity, so each one is drawn once into a bitmap that can be moved and faded cheaply.
    pub fn emoji(&self, s: &'static str, r: Rect, size: f32) -> Result<()> {
        let key = (s, size.to_bits(), self.scale.to_bits());
        let side = (size * 1.6).ceil();
        let cached = self.emoji.borrow().get(&key).cloned();
        let bitmap = match cached {
            Some(bitmap) => bitmap,
            None => unsafe {
                let format = self.format(w!("Segoe UI Emoji"), DWRITE_FONT_WEIGHT_NORMAL, size, Align::Center)?;
                let area = D2D_SIZE_F { width: side, height: side };
                let target = self.target.CreateCompatibleRenderTarget(
                    Some(&area), None, None, D2D1_COMPATIBLE_RENDER_TARGET_OPTIONS_NONE,
                )?;
                let brush = target.CreateSolidColorBrush(&D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }, None)?;
                let utf16: Vec<u16> = s.encode_utf16().collect();
                target.BeginDraw();
                target.Clear(None);
                target.DrawText(
                    &utf16, &format, &Rect::new(0.0, 0.0, side, side).d2d(), &brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, DWRITE_MEASURING_MODE_NATURAL,
                );
                target.EndDraw(None, None)?;
                let bitmap: ID2D1Bitmap = target.GetBitmap()?;
                self.emoji.borrow_mut().insert(key, bitmap.clone());
                bitmap
            },
        };
        let place = Rect::new(r.x + (r.w - side) / 2.0, r.y + (r.h - side) / 2.0, side, side);
        unsafe {
            self.target.DrawBitmap(
                &bitmap, Some(&place.d2d()), self.opacity, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None,
            )
        };
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn write(
        &self, s: &str, font: PCWSTR, weight: DWRITE_FONT_WEIGHT, r: Rect, size: f32, align: Align, color: impl Into<Paint>,
    ) -> Result<()> {
        let format = self.format(font, weight, size, align)?;
        let utf16: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            self.target.DrawText(
                &utf16, &format, &r.d2d(), &self.brush(color.into()),
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        Ok(())
    }

    /// Draws a picture stretched over `place` but visible only inside the rounded `shape`.
    pub fn picture(&mut self, image: &Arc<Image>, place: Rect, shape: Rect, radius: f32) -> Result<()> {
        unsafe {
            if !self.images.iter().any(|(i, _)| Arc::ptr_eq(i, image)) {
                let size = D2D_SIZE_U { width: image.width, height: image.height };
                let properties = D2D1_BITMAP_PROPERTIES { pixelFormat: PIXELS, dpiX: 96.0, dpiY: 96.0 };
                let bitmap = self.target.CreateBitmap(
                    size, Some(image.pixels.as_ptr() as _), image.width * 4, &properties,
                )?;
                let smooth = D2D1_BITMAP_BRUSH_PROPERTIES {
                    interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    ..Default::default()
                };
                let brush = self.target.CreateBitmapBrush(&bitmap, Some(&smooth), None)?;
                if self.images.len() == 12 {
                    self.images.remove(0);
                }
                self.images.push((image.clone(), brush));
            }
            let brush = &self.images.iter().find(|(i, _)| Arc::ptr_eq(i, image)).unwrap().1;
            brush.SetTransform(&Matrix3x2 {
                M11: place.w / image.width as f32, M12: 0.0,
                M21: 0.0, M22: place.h / image.height as f32,
                M31: place.x, M32: place.y,
            });
            brush.SetOpacity(self.opacity);
            let shape = D2D1_ROUNDED_RECT { rect: shape.d2d(), radiusX: radius, radiusY: radius };
            self.target.FillRoundedRectangle(&shape, brush);
        }
        Ok(())
    }
}

const PIXELS: D2D1_PIXEL_FORMAT =
    D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED };
