//! Colours: the island's background, and text that stays readable anywhere on it.
pub type Color = [f32; 4];

pub const WHITE: Color = [1.0; 4];
const BLACK: Color = [0.07, 0.07, 0.09, 1.0];
pub const GREEN: Color = [0.204, 0.78, 0.349, 1.0];
pub const ORANGE: Color = [1.0, 0.584, 0.0, 1.0];
pub const RED: Color = [1.0, 0.231, 0.188, 1.0];

pub const MAX_COLORS: usize = 5;
/// 12 steps, so 2 to 5 evenly spaced colours all land exactly on a stop.
pub const STOPS: usize = 13;

/// What to draw with. Ink is white or black depending on the background behind each pixel.
#[derive(Clone, Copy, PartialEq)]
pub enum Paint {
    Ink(f32),
    Dim,
    /// The opposite of ink, for text on an ink-filled shape
    Paper,
    Color(Color),
}

pub const INK: Paint = Paint::Ink(1.0);
pub const DIM: Paint = Paint::Dim;

impl From<Color> for Paint {
    fn from(color: Color) -> Self {
        Paint::Color(color)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// Background from left to right
    pub stops: [Color; STOPS],
    /// How far the gradient also runs from top to bottom: 0 is straight, 1 is corner to corner
    pub slant: f32,
    /// Spectrum colour; transparent means ink
    pub accent: Color,
}

impl Look {
    pub fn solid(color: u32) -> Self {
        Self::gradient(&[color])
    }

    /// Evenly spaced colours from left to right.
    pub fn gradient(colors: &[u32]) -> Self {
        let colors: Vec<Color> = colors.iter().map(|&c| rgb(c)).collect();
        Self { stops: std::array::from_fn(|i| sample(&colors, i as f32 / (STOPS - 1) as f32)), slant: 0.0, accent: [1.0, 1.0, 1.0, 0.0] }
    }

    /// The cover's two dominant colours, darkened until white text is readable on them.
    pub fn album(bgra: &[u8]) -> Self {
        let mut bins = [(0.0f32, [0.0f32; 3]); 512];
        for p in bgra.chunks_exact(4).step_by(3) {
            let c = [p[2], p[1], p[0]].map(|v| v as f32 / 255.0);
            let bin = &mut bins[c.iter().fold(0, |i, v| i * 8 + (v * 7.99) as usize)];
            let weight = 0.1 + chroma(c);
            bin.0 += weight;
            for (sum, v) in bin.1.iter_mut().zip(c) {
                *sum += v * weight;
            }
        }
        let color = |(weight, [r, g, b]): (f32, [f32; 3])| [r / weight, g / weight, b / weight, 1.0];
        let filled = || bins.iter().copied().filter(|b| b.0 > 0.0);
        let Some(first) = filled().max_by(|a, b| a.0.total_cmp(&b.0)).map(color) else { return Self::solid(0) };
        let distance = |c: Color| (0..3).map(|i| (c[i] - first[i]).abs()).sum::<f32>();
        let score = |b: (f32, [f32; 3])| b.0 * distance(color(b));
        let second = filled().max_by(|a, b| score(*a).total_cmp(&score(*b))).map(color).unwrap();

        let vivid = if chroma([second[0], second[1], second[2]]) > chroma([first[0], first[1], first[2]]) { second } else { first };
        let max = vivid[0].max(vivid[1]).max(vivid[2]).max(0.01);
        let accent = mix([vivid[0] / max, vivid[1] / max, vivid[2] / max, 1.0], WHITE, 0.25);
        let (from, to) = (darken(first, 0.09), darken(second, 0.035));
        Self { stops: std::array::from_fn(|i| mix(from, to, i as f32 / (STOPS - 1) as f32)), slant: 1.0, accent }
    }

    /// Moves towards `goal`; returns false once it has arrived.
    pub fn approach(&mut self, goal: &Look, amount: f32) -> bool {
        let near = |a: &Color, b: &Color| a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 0.004);
        for (from, to) in self.stops.iter_mut().zip(goal.stops) {
            *from = mix(*from, to, amount);
        }
        self.accent = mix(self.accent, goal.accent, amount);
        self.slant += (goal.slant - self.slant) * amount;
        let arrived = self.stops.iter().zip(&goal.stops).all(|(a, b)| near(a, b))
            && near(&self.accent, &goal.accent)
            && (self.slant - goal.slant).abs() < 0.01;
        if arrived {
            *self = *goal;
        }
        !arrived
    }

    pub fn background(&self, t: f32) -> Color {
        sample(&self.stops, t)
    }
}

fn sample(colors: &[Color], t: f32) -> Color {
    let position = t.clamp(0.0, 1.0) * (colors.len() - 1) as f32;
    let i = (position as usize).min(colors.len().saturating_sub(2));
    mix(colors[i], colors[(i + 1).min(colors.len() - 1)], position - i as f32)
}

/// A wallpaper's colours from left to right, changed so the island stands out from it: in reverse
/// order, and with the brightness flipped wherever that alone would still blend in.
pub fn against_wallpaper(columns: &[Color]) -> Vec<u32> {
    columns
        .iter()
        .zip(columns.iter().rev())
        .map(|(behind, &color)| {
            const VISIBLE: f32 = 3.0;
            let mut color = color;
            if contrast(color, *behind) < VISIBLE {
                // Swapping the lightest and darkest channel keeps the hue.
                let sum = color[0].max(color[1]).max(color[2]) + color[0].min(color[1]).min(color[2]);
                let shift = 1.0 - sum;
                color = [color[0] + shift, color[1] + shift, color[2] + shift, 1.0].map(|v| v.clamp(0.0, 1.0));
            }
            let pole = readable_on(*behind);
            while contrast(color, *behind) < VISIBLE {
                color = mix(color, pole, 0.1);
            }
            to_rgb(color)
        })
        .collect()
}

pub fn mix(a: Color, b: Color, t: f32) -> Color {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

pub fn rgb(c: u32) -> Color {
    [(c >> 16 & 255) as f32 / 255.0, (c >> 8 & 255) as f32 / 255.0, (c & 255) as f32 / 255.0, 1.0]
}

pub fn to_rgb(c: Color) -> u32 {
    (0..3).fold(0, |n, i| n << 8 | (c[i].clamp(0.0, 1.0) * 255.0).round() as u32)
}

fn chroma(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

pub fn luminance(c: Color) -> f32 {
    let linear = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    0.2126 * linear(c[0]) + 0.7152 * linear(c[1]) + 0.0722 * linear(c[2])
}

fn contrast(a: Color, b: Color) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// White or near-black, whichever reads better.
pub fn readable_on(c: Color) -> Color {
    if contrast(c, WHITE) >= contrast(c, BLACK) { WHITE } else { BLACK }
}

/// Ink softened towards the background, but never below readable contrast.
pub fn dim_on(c: Color) -> Color {
    let ink = readable_on(c);
    let soft = [0.27, 0.18, 0.09].into_iter().map(|t| mix(ink, c, t)).find(|d| contrast(*d, c) >= 4.5);
    soft.unwrap_or(ink)
}

pub fn paper_on(c: Color) -> Color {
    if readable_on(c) == WHITE { BLACK } else { WHITE }
}

fn darken(mut c: Color, limit: f32) -> Color {
    while luminance(c) > limit {
        c = mix(c, [0.0, 0.0, 0.0, 1.0], 0.05);
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cover(colors: &[[u8; 3]]) -> Vec<u8> {
        (0..6000).flat_map(|i| { let [r, g, b] = colors[i * colors.len() / 6000]; [b, g, r, 255] }).collect()
    }

    #[test]
    fn text_is_readable_at_every_point() {
        let mut looks = vec![
            Look::solid(0x777777), Look::solid(0xFF0000), Look::gradient(&[0xFFFFFF, 0]),
            Look::gradient(&[0xFFE600, 0x0011FF, 0x00FF66, 0xFF00AA, 0x808080]),
        ];
        for c in [[255, 255, 255], [0, 0, 0], [255, 230, 0], [0, 200, 255], [128, 128, 128]] {
            looks.push(Look::album(&cover(&[c, [240, 240, 240]])));
        }
        for look in looks {
            for i in 0..=100 {
                let behind = look.background(i as f32 / 100.0);
                assert!(contrast(readable_on(behind), behind) >= 4.2, "{behind:?}");
                assert!(contrast(dim_on(behind), behind) >= 4.2, "{behind:?}");
                assert!(contrast(paper_on(behind), readable_on(behind)) > 15.0);
            }
        }
    }

    #[test]
    fn gradient_keeps_every_picked_color() {
        let colors = [0xFF0000, 0x00FF00, 0x0000FF, 0xFFFFFF, 0x102030];
        for n in 1..=MAX_COLORS {
            let look = Look::gradient(&colors[..n]);
            for (i, &c) in colors[..n].iter().enumerate() {
                assert_eq!(to_rgb(look.background(i as f32 / (n - 1).max(1) as f32)), c);
            }
        }
    }

    #[test]
    fn wallpaper_colors_are_reversed_and_visible() {
        let check = |columns: &[u32]| {
            let columns: Vec<Color> = columns.iter().map(|&c| rgb(c)).collect();
            let island = against_wallpaper(&columns);
            for (c, behind) in island.iter().zip(&columns) {
                assert!(contrast(rgb(*c), *behind) >= 2.9, "{c:06x} on {behind:?}");
            }
            island
        };
        // Dark on the left, white on the right: the island runs from white to dark.
        let island = check(&[0x101010, 0x303030, 0x808080, 0xD0D0D0, 0xFFFFFF]);
        assert_eq!((island[0], island[4]), (0xFFFFFF, 0x101010));
        // Dark everywhere: reversing is not enough, so it turns light.
        assert!(check(&[0x202020, 0x282828, 0x303030, 0x2A2A2A, 0x181818]).iter().all(|&c| luminance(rgb(c)) > 0.4));
        check(&[0x808080; 5]);
        check(&[0xFF0000, 0xFF0000, 0x00FF00, 0x0000FF, 0x0000FF]);
        // A dark blue wallpaper gives a light blue island.
        let blue = check(&[0x001040; 5])[0];
        assert!(blue & 255 > blue >> 16, "{blue:06x}");
    }

    #[test]
    fn album_look_keeps_the_covers_hues() {
        let l = Look::album(&cover(&[[200, 20, 20], [200, 20, 20], [20, 40, 200]]));
        assert!(l.stops[0][0] > 3.0 * l.stops[0][2], "red first {:?}", l.stops[0]);
        assert!(l.stops[12][2] > 3.0 * l.stops[12][0], "then blue {:?}", l.stops[12]);
        Look::album(&[]); // must not panic
    }
}
