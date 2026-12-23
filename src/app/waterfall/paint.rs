//! Vertical, time-based motion. All tracks in a formation share the same start clock.
use super::{Kind, Object};
use ratatui::{buffer::Buffer, layout::Rect, style::Color};
use std::sync::LazyLock;

const RGB: [u32; 21] = [
    0x0c141c, 0x131e26, 0x1f232b, 0x272e3a, 0x1e3156, 0x273a5e, 0x253d93, 0x3165d4, 0x96b7f6,
    0xdbe2f5, 0xf5f8ff, 0xd6e0ff, 0xfaf7ff, 0x121e30, 0x172633, 0x1e305b, 0x273e5b, 0x3333c5,
    0x598cf6, 0x9dc7f9, 0xbbddff,
];
const INDEX: [u8; 21] = [
    233, 234, 235, 236, 237, 60, 25, 26, 111, 189, 231, 189, 231, 236, 235, 237, 60, 63, 33, 153,
    153,
];
const POWER: [u8; 21] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 2, 3, 4, 5, 6, 7, 8, 7,
];
const TIP: usize = 11;
const HOT: usize = 12;
const DIM: usize = 20;
static DEPTH: LazyLock<u8> = LazyLock::new(|| {
    let term = std::env::var("TERM").unwrap_or_default();
    let color = std::env::var("COLORTERM").unwrap_or_default();
    if matches!(color.as_str(), "truecolor" | "24bit") || term.contains("direct") {
        24
    } else if term.contains("256") {
        8
    } else {
        4
    }
});
pub(super) fn color(i: usize) -> Color {
    match *DEPTH {
        24 => {
            let [_, r, g, b] = RGB[i].to_be_bytes();
            Color::Rgb(r, g, b)
        }
        8 => Color::Indexed(INDEX[i]),
        _ => match POWER[i] {
            0..=1 => Color::Black,
            2..=5 => Color::DarkGray,
            6..=7 => Color::LightBlue,
            8..=9 => Color::Gray,
            _ => Color::White,
        },
    }
}
pub(super) fn background() -> Color {
    match *DEPTH {
        24 => Color::Rgb(10, 11, 13),
        8 => Color::Indexed(232),
        _ => Color::Black,
    }
}

fn noise(mut n: u32) -> u32 {
    for _ in 0..2 {
        n = (n ^ (n >> 16)).wrapping_mul(0x45d9f3b);
    }
    n ^ (n >> 16)
}
fn fraction(seed: u32) -> f32 {
    (noise(seed) % 65536) as f32 / 65536.
}
fn flicker(
    seed: u32,
    elapsed: f32,
    shade: usize,
    front: usize,
    rear: Option<usize>,
) -> Option<usize> {
    let time = (elapsed * 1000.) as u32 + noise(seed) % 650;
    let sample = noise(seed ^ (time / 650).wrapping_mul(0x9e3779b9));
    if time % 650 >= 400 || sample % 100 >= 80 {
        Some(shade)
    } else if shade == front || sample & 0x10000 != 0 {
        rear
    } else {
        Some(front)
    }
}

#[derive(Debug, Clone)]
struct Rail {
    x: i32,
    delay: f32,
    speed: f32,
    len: i32,
    seed: u32,
    hot: i32,
    standard: i32,
    fringe: [bool; 2],
}

#[derive(Debug, Clone)]
pub(super) struct Fall {
    pub object: Object,
    pub age: f32,
    rails: Vec<Rail>,
    width: i32,
    height: i32,
    end: f32,
}

impl Fall {
    pub fn new(object: Object, area: Rect, seed: u32) -> Self {
        let width = i32::from(area.width.max(1));
        let height = i32::from(area.height.max(1));
        let k = object.kind;
        let shape = k.shape();
        let scale = if object.bytes == 0 || k == Kind::Chain {
            1.
        } else {
            (1. + 0.24 * (object.bytes as f32 / shape.bytes).log2()).clamp(0.68, 2.3)
        };
        let base = (height as f32 * 0.34).max(4.);
        let speed = base / scale.sqrt();
        let mut tracks = shape.tracks.to_vec();
        let mut length = shape.length;
        match k {
            Kind::Chain => {
                tracks.clear();
                let radius = (width as f32 * 0.45) as i16;
                let mut x = -radius;
                let mut n = seed;
                let mut next = || {
                    n = n.wrapping_add(1);
                    fraction(n)
                };
                while x <= radius {
                    let cluster = next() * 6.;
                    for _ in 0..3 + (next() * 7.) as usize {
                        let mut start = if tracks.is_empty() {
                            0.
                        } else {
                            cluster + next() * 2.
                        };
                        while start < 40. {
                            let duration = 1.8 + next() * 4.7;
                            tracks.push((x, duration, (start * speed).round() as u16));
                            start += duration + 0.8 + next() * 1.6;
                        }
                        x += 1;
                        if x > radius {
                            break;
                        }
                    }
                    x = x.saturating_add(1 + (next() * 3.) as i16);
                }
                length = speed;
            }
            Kind::Cheat => {
                let spread = ((width as f32 * 0.22) as i16 / 4).max(1);
                tracks.clear();
                for g in [-3i16, 0, 3] {
                    for &(x, l, d) in shape.tracks {
                        tracks.push((
                            x + g * spread,
                            l * if g == 0 { 1. } else { 0.68 },
                            d + g.unsigned_abs() * 2,
                        ));
                    }
                }
            }
            Kind::Oracle => {
                length *= speed;
                if width >= 29 {
                    tracks = vec![(-15, 0.65, 14)];
                    tracks.extend(
                        Kind::Registration
                            .shape()
                            .tracks
                            .iter()
                            .map(|&(x, f, d)| (x * 2, f, d * 2)),
                    );
                    tracks.push((11, 0.55, 2));
                }
            }
            _ => {}
        }
        let left = tracks.iter().map(|t| t.0).min().unwrap() as i32;
        let right = tracks.iter().map(|t| t.0).max().unwrap() as i32;
        let room = (width - right + left).max(1);
        let start = if matches!(k, Kind::Chain | Kind::Cheat) {
            width / 2 + left
        } else {
            (fraction(seed) * room as f32) as i32
        };
        let mut rails = Vec::with_capacity(tracks.len());
        let mut end = 0f32;
        for (i, (offset, f, delay)) in tracks.into_iter().enumerate() {
            let x = start
                + (i32::from(offset) - left) * (right - left).min(width - 1)
                    / (right - left).max(1);
            let seed = seed.wrapping_add(i as u32 * 3919);
            let variation = fraction(seed) * 2. - 1.;
            let speed = speed
                * if matches!(k, Kind::Pos | Kind::Pow) {
                    1. + 0.025 * (1. - delay as f32) + 0.01 * variation
                } else {
                    1. + 0.055 * variation
                };
            let len = (length * scale * f).round().max(3.) as i32;
            let hot = match k {
                Kind::Chain => 4,
                Kind::Cheat | Kind::Oracle => 3,
                _ => 0,
            };
            let standard = if hot == 0 {
                1
            } else if fraction(seed ^ 31415) < (0.55 + 2. * (1. - speed / base)).clamp(0.15, 0.85) {
                1 + (noise(seed) % 3) as i32
            } else {
                0
            };
            let fringe = [i32::from(offset) == left, i32::from(offset) == right];
            end = end.max((height + len + i32::from(delay)) as f32 / speed);
            rails.push(Rail {
                x,
                delay: delay as f32,
                speed,
                len,
                seed,
                hot,
                standard,
                fringe,
            });
        }
        Self {
            object,
            age: 0.,
            rails,
            width,
            height,
            end,
        }
    }
    pub fn preview(&mut self, elapsed: f32) {
        self.age = elapsed % self.end;
    }
    pub fn alive(&self) -> bool {
        self.age < self.end
    }
}

pub(super) struct Canvas<'a> {
    buf: &'a mut Buffer,
    area: Rect,
    power: Vec<u8>,
}
impl<'a> Canvas<'a> {
    pub fn new(buf: &'a mut Buffer, area: Rect, t: f32) -> Self {
        let mut canvas = Self {
            buf,
            area,
            power: vec![0; usize::from(area.width) * usize::from(area.height)],
        };
        for x in 0..i32::from(area.width) {
            let seed = noise(x as u32 + 8701);
            if seed % 100 >= 79 {
                continue;
            }
            let len = 5 + (seed % 9) as i32;
            let range = len + i32::from(area.height);
            let head = ((seed >> 8) as i32 + (t * (1. + fraction(seed) * 3.)) as i32) % range;
            for d in 0..len {
                let y = head - d;
                let tone =
                    ((seed >> 20) % 3) as usize + if d == 0 { 2 } else { usize::from(d < 3) };
                canvas.dot(x, y, b".:+*"[(x + y).rem_euclid(4) as usize], tone);
            }
        }
        canvas
    }
    fn dot(&mut self, x: i32, y: i32, ch: u8, shade: usize) {
        if x < 0 || y < 0 || x >= i32::from(self.area.width) || y >= i32::from(self.area.height) {
            return;
        }
        let power = &mut self.power[y as usize * usize::from(self.area.width) + x as usize];
        if POWER[shade] >= *power {
            *power = POWER[shade];
            self.buf[(self.area.x + x as u16, self.area.y + y as u16)]
                .set_char(char::from(ch))
                .set_fg(color(shade));
        }
    }
    pub fn spurt(&mut self, x: u32, head: i32, txid: &str) {
        for (d, shade) in [DIM, 17, 15, 13].into_iter().enumerate() {
            if let Some(&c) = txid.as_bytes().get(d) {
                self.dot(
                    (x % u32::from(self.area.width.max(1))) as i32,
                    head - d as i32,
                    c,
                    shade,
                );
            }
        }
    }
    pub fn fall(&mut self, fall: &Fall) -> Option<(u16, u16)> {
        let k = fall.object.kind;
        let muted = matches!(k, Kind::Payment | Kind::Pending);
        let mut anchor = None;
        let glyphs = fall.object.glyphs.as_bytes();
        if glyphs.is_empty() {
            return None;
        }
        let h = i32::from(self.area.height);
        for r in &fall.rails {
            let x = r.x * i32::from(self.area.width) / fall.width;
            let ratio = h as f32 / fall.height as f32;
            let head = ((fall.age * r.speed - r.delay) * ratio).floor() as i32;
            let len = (r.len as f32 * ratio).round().max(3.) as i32;
            if head < 0 || head - len >= h {
                continue;
            }
            if head < h && anchor.is_none_or(|(_, y)| head > i32::from(y)) {
                anchor = Some((x as u16, head as u16));
            }
            let glyph = |y: i32| glyphs[(y as usize).wrapping_add(r.seed as usize) % glyphs.len()];
            for (side, enabled) in [-1, 1].into_iter().zip(r.fringe) {
                if !enabled {
                    continue;
                }
                let leading = head - (len / 6).clamp(1, 4);
                let trail = (len * 44 / 100).max(3);
                for d in (leading - h + 1).max(0)..trail.min(leading + 1) {
                    self.dot(
                        x + side,
                        leading - d,
                        glyph(leading - d),
                        usize::from(d < trail / 2),
                    );
                }
            }
            let tip = if muted { DIM } else { TIP };
            let top = if muted { 17 } else { 19 };
            let band = |d: i32| {
                if d < r.hot {
                    HOT
                } else if d < r.hot + r.standard {
                    tip
                } else {
                    top - (5 * d / len).min(4) as usize
                }
            };
            for d in (head - h + 1).max(0)..len.min(head + 1) {
                let y = head - d;
                let seed = r.seed.wrapping_add((d as u32).wrapping_mul(743));
                if matches!(k, Kind::ShieldIn | Kind::ShieldOut | Kind::Cheat)
                    && d >= 3
                    && noise(seed ^ ((fall.age * 7.) as u32)) % 100 < 38
                {
                    continue;
                }
                if matches!(k, Kind::ReserveBurn | Kind::ConsumptionBurn) && d % 6 >= 3 {
                    continue;
                }
                let shade = band(d);
                let (front, rear) = if shade == HOT {
                    (HOT, Some(band(r.hot)))
                } else if shade == tip {
                    (band(0), Some(band(r.hot + r.standard)))
                } else {
                    let first = (r.hot + r.standard).max(1);
                    let b = (top - shade) as i32;
                    let start = ((b * len + 4) / 5).max(first);
                    let next = ((b + 1) * len + 4) / 5;
                    (band(start - 1), (next < len).then(|| band(next)))
                };
                if let Some(c) = flicker(seed, fall.age, shade, front, rear) {
                    self.dot(x, y, glyph(y), c);
                }
            }
        }
        anchor
    }
}
