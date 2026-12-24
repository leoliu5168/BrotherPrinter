//! 8-bit gray -> 1 bit.
//!
//! A 45 degree clustered-dot screen instead of error diffusion: a laser at 600 dpi cannot hold
//! single isolated pixels reliably, clusters reproduce evenly; every pixel is independent, so
//! bands need no shared state; and the regular pattern compresses far better, which is what
//! limits speed over 2.4 GHz Wi-Fi. Text and lines never reach the screen: they are rendered
//! without anti-aliasing, and near-black / near-white are snapped to solid.

const TILE: usize = 24;
const SOLID_BELOW: u8 = 32;
const PAPER_ABOVE: u8 = 247;

/// Laser dots spread on paper; without compensation photos print too dark.
const DOT_GAIN_EXPONENT: f32 = 0.82;

pub struct Screen {
    /// Pixel is black when `gray < threshold`. Never 0, so white stays white.
    thresholds: [[u8; TILE]; TILE],
    tone: [u8; 256],
}

/// Maps the gray of the original's paper to white before anything else (used for copies).
#[derive(Clone, Copy)]
pub struct Levels {
    pub black: u8,
    pub white: u8,
}

impl Levels {
    pub const DOCUMENT: Levels = Levels { black: 0, white: 255 };
    /// Scanned paper is never pure white nor scanned ink pure black.
    pub const COPY: Levels = Levels { black: 40, white: 218 };
}

impl Screen {
    pub fn new(dpi: u32, darkness: i8, levels: Levels) -> Self {
        // Cell diagonal in pixels: about 106 lines per inch at 600 dpi, 141 at 1200.
        let period = if dpi >= 1200 { 12 } else { 8 };
        Self { thresholds: clustered(period), tone: tone_curve(darkness, levels) }
    }

    /// `x0`, `y0` are the page position of the first pixel so that bands join seamlessly.
    pub fn line(&self, gray: &[u8], y: usize, bits: &mut [u8]) {
        let row = &self.thresholds[y % TILE];
        for (chunk, (n, out)) in gray.chunks(8).zip(bits.iter_mut().enumerate()) {
            // Most of a page is paper.
            if chunk.iter().all(|g| *g == 255) && self.tone[255] == 255 {
                *out = 0;
                continue;
            }
            let mut byte = 0;
            for (i, g) in chunk.iter().enumerate() {
                let black = self.tone[usize::from(*g)] < row[(n * 8 + i) % TILE];
                byte |= u8::from(black) << (7 - i);
            }
            *out = byte;
        }
    }
}

fn tone_curve(darkness: i8, levels: Levels) -> [u8; 256] {
    let exponent = DOT_GAIN_EXPONENT * 2f32.powf(f32::from(darkness.clamp(-50, 50)) / 50.0);
    let (black, white) = (f32::from(levels.black), f32::from(levels.white));
    std::array::from_fn(|g| {
        let v = ((g as f32 - black) / (white - black)).clamp(0.0, 1.0);
        match (v * 255.0).round() as u8 {
            v if v < SOLID_BELOW => 0,
            v if v > PAPER_ABOVE => 255,
            v => ((f32::from(v) / 255.0).powf(exponent) * 255.0).round().clamp(1.0, 254.0) as u8,
        }
    })
}

fn clustered(period: usize) -> [[u8; TILE]; TILE] {
    debug_assert!(TILE.is_multiple_of(period));
    let mut cells: Vec<(f32, usize, usize)> = Vec::with_capacity(TILE * TILE);
    let turn = std::f32::consts::TAU / period as f32;
    for y in 0..TILE {
        for x in 0..TILE {
            // Pixel centres, so that the dot grows symmetrically.
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let height = ((fx + fy) * turn).cos() + ((fx - fy) * turn).cos();
            // Let neighbouring dots grow one after the other: more gray steps than one cell has.
            let (cx, cy) = (x / (period / 2), y / (period / 2));
            let order = ((cx * 5 + cy * 3) % 7) as f32;
            cells.push((height + order * 1e-3, x, y));
        }
    }
    cells.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut out = [[0; TILE]; TILE];
    let n = cells.len();
    for (rank, (_, x, y)) in cells.into_iter().enumerate() {
        // The dot centre turns black first, i.e. has the highest threshold.
        out[y][x] = (254 - rank * 254 / n).clamp(1, 254) as u8;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn coverage(screen: &Screen, gray: u8) -> f32 {
        let line = vec![gray; 480];
        let mut bits = vec![0; 60];
        let mut black = 0;
        for y in 0..240 {
            screen.line(&line, y, &mut bits);
            black += bits.iter().map(|b| b.count_ones()).sum::<u32>();
        }
        black as f32 / (480.0 * 240.0)
    }

    #[test]
    fn solid_stays_solid_and_tones_are_monotonic() {
        for dpi in [600, 1200] {
            let screen = Screen::new(dpi, 0, Levels::DOCUMENT);
            assert_eq!(coverage(&screen, 255), 0.0);
            assert_eq!(coverage(&screen, 250), 0.0);
            assert_eq!(coverage(&screen, 0), 1.0);
            assert_eq!(coverage(&screen, 20), 1.0);
            let steps: Vec<f32> = (0..=255).rev().map(|g| coverage(&screen, g)).collect();
            assert!(steps.windows(2).all(|w| w[0] <= w[1]));
            let distinct = steps.windows(2).filter(|w| w[0] != w[1]).count();
            assert!(distinct > 100, "only {distinct} gray steps");
            assert!((0.3..0.5).contains(&coverage(&screen, 128)));
        }
    }

    #[test]
    fn darkness_moves_the_midtones_only() {
        let at = |d, g| coverage(&Screen::new(600, d, Levels::DOCUMENT), g);
        assert!(at(-50, 128) < at(0, 128) && at(0, 128) < at(50, 128));
        for d in [-50, 0, 50] {
            assert_eq!((at(d, 255), at(d, 0)), (0.0, 1.0));
        }
    }

    #[test]
    fn copies_drop_the_paper_tint() {
        let screen = Screen::new(600, 0, Levels::COPY);
        assert_eq!(coverage(&screen, 225), 0.0);
        assert_eq!(coverage(&screen, 45), 1.0);
    }
}
