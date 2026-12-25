//! Copies of identity cards: find the card on the glass, take the tint out of it, and lay it out on
//! the paper in its own size.
use bp_print::GrayPage;
use bp_types::{AppError, ErrorCode, PaperSize, Result};

/// Every card of this kind (ISO 7810 ID-1), in millimetres.
const CARD: (f32, f32) = (85.6, 54.0);
/// Where the middle of a card goes when it has the page for itself; the two of a page are at one
/// and at two thirds.
const ALONE: f32 = 1.0 / 3.0;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Area {
    left: usize,
    top: usize,
    width: usize,
    height: usize,
}

/// The card alone, without its tint.
pub fn cut(glass: &GrayPage, upside_down: bool) -> GrayPage {
    let area = find(glass);
    let tone = tones(glass, area);
    let mut pixels = Vec::with_capacity(area.width * area.height);
    for y in area.top..area.top + area.height {
        let row = y * glass.width as usize + area.left;
        pixels.extend(glass.pixels[row..row + area.width].iter().map(|g| tone[usize::from(*g)]));
    }
    if upside_down {
        pixels.reverse();
    }
    GrayPage { width: area.width as u32, height: area.height as u32, dpi: glass.dpi, pixels }
}

/// A page of `paper` with one card, or with two of them, one above the other.
pub fn lay_out(cards: &[GrayPage], paper: PaperSize) -> GrayPage {
    let dpi = cards[0].dpi;
    let px = |mm: f32| (mm / 25.4 * f32::from(dpi)).round() as usize;
    let (w, h) = paper.size_tenth_mm();
    let (width, height) = (px(w as f32 / 10.0), px(h as f32 / 10.0));
    let mut pixels = vec![255; width * height];
    for (nth, card) in cards.iter().enumerate() {
        let (w, h) = (card.width as usize, card.height as usize);
        let middle = height as f32 * if cards.len() == 1 { ALONE } else { (nth + 1) as f32 / 3.0 };
        let left = (width / 2).saturating_sub(w / 2);
        let top = (middle as usize).saturating_sub(h / 2);
        for (y, line) in card.pixels.chunks_exact(w).enumerate().take(height - top) {
            let to = (top + y) * width + left;
            let n = w.min(width - left);
            pixels[to..to + n].copy_from_slice(&line[..n]);
        }
    }
    GrayPage { width: width as u32, height: height as u32, dpi, pixels }
}

/// For the screen: a third of the size is plenty.
pub fn picture(card: &GrayPage) -> Result<Vec<u8>> {
    const STEP: usize = 3;
    let (w, h) = (card.width as usize / STEP, card.height as usize / STEP);
    let mut small = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let rows = (0..STEP).map(|dy| (y * STEP + dy) * card.width as usize + x * STEP);
            let sum: u32 = rows.flat_map(|at| &card.pixels[at..at + STEP]).map(|g| u32::from(*g)).sum();
            small.push((sum / (STEP * STEP) as u32) as u8);
        }
    }
    let mut out = Vec::with_capacity(64 << 10);
    jpeg_encoder::Encoder::new(&mut out, 85)
        .encode(&small, w as u16, h as u16, jpeg_encoder::ColorType::Luma)
        .map_err(|e| AppError::new(ErrorCode::Internal, e.to_string()))?;
    Ok(out)
}

/// The card on the glass. What stands out from the lid is measured in squares of a millimetre; when
/// that is not the size of a card, it is where the user was asked to put it: in the corner.
fn find(page: &GrayPage) -> Area {
    let mm = f32::from(page.dpi) / 25.4;
    let (width, height) = (page.width as usize, page.height as usize);
    let (columns, rows) = ((width as f32 / mm) as usize, (height as f32 / mm) as usize);
    let square = |c: usize, r: usize| {
        let (x0, y0) = ((c as f32 * mm) as usize, (r as f32 * mm) as usize);
        let (mut sum, mut low, mut high, mut n) = (0u32, 255u8, 0u8, 0u32);
        for y in (y0..(y0 + mm as usize).min(height)).step_by(3) {
            for x in (x0..(x0 + mm as usize).min(width)).step_by(3) {
                let g = page.pixels[y * width + x];
                (sum, low, high, n) = (sum + u32::from(g), low.min(g), high.max(g), n + 1);
            }
        }
        (sum / n.max(1), u32::from(high - low))
    };
    let squares: Vec<_> = (0..rows).flat_map(|r| (0..columns).map(move |c| (c, r))).map(|(c, r)| square(c, r)).collect();
    // The lid is the brightest and most even thing there is.
    let mut even: Vec<u32> = squares.iter().filter(|(_, spread)| *spread < 12).map(|(mean, _)| *mean).collect();
    even.sort_unstable();
    let lid = even.get(even.len() * 9 / 10).copied().unwrap_or(240);
    let stands_out = |c: usize, r: usize| {
        let (mean, spread) = squares[r * columns + c];
        mean + 9 < lid || spread > 28
    };
    // A line of the card stands out in many places; dust and the shadow of the frame do not.
    let across: Vec<usize> = (2..columns).filter(|c| (2..rows).filter(|r| stands_out(*c, *r)).count() >= 12).collect();
    let down: Vec<usize> = (2..rows).filter(|r| (2..columns).filter(|c| stands_out(*c, *r)).count() >= 12).collect();
    let corner = |(w, h): (f32, f32)| (0.0, 0.0, w + 9.0, h + 9.0);
    let (left, top, right, bottom) = match (across.first(), across.last(), down.first(), down.last()) {
        (Some(l), Some(r), Some(t), Some(b)) => {
            let (w, h) = ((r - l + 1) as f32, (b - t + 1) as f32);
            // Larger when it lies askew; smaller means that a part of it was not seen.
            let near = |got: f32, card: f32| (-3.0..9.0).contains(&(got - card));
            let fits = |(cw, ch): (f32, f32)| near(w, cw) && near(h, ch);
            if fits(CARD) || fits((CARD.1, CARD.0)) {
                (*l as f32 - 1.0, *t as f32 - 1.0, *r as f32 + 2.0, *b as f32 + 2.0)
            } else {
                corner(if h > w + 10.0 { (CARD.1, CARD.0) } else { CARD })
            }
        }
        _ => corner(CARD),
    };
    let x = |v: f32| ((v.max(0.0) * mm) as usize).min(width);
    let y = |v: f32| ((v.max(0.0) * mm) as usize).min(height);
    Area { left: x(left), top: y(top), width: x(right) - x(left), height: y(bottom) - y(top) }
}

/// Cards are printed on a tint with fine lines all over, which would come out as a gray veil. The tint
/// becomes white, and everything else gets lighter, because small dots grow on paper.
fn tones(page: &GrayPage, area: Area) -> [u8; 256] {
    let mut counts = [0usize; 256];
    for y in area.top..area.top + area.height {
        let row = y * page.width as usize + area.left;
        page.pixels[row..row + area.width].iter().for_each(|g| counts[usize::from(*g)] += 1);
    }
    let all: usize = counts.iter().sum();
    let at = |share: f32| {
        let mut seen = 0;
        counts.iter().position(|n| {
            seen += n;
            seen as f32 >= all as f32 * share
        })
    };
    let white = at(0.45).unwrap_or(210).clamp(150, 222) as f32;
    let black = at(0.01).unwrap_or(30).min(70) as f32;
    std::array::from_fn(|g| {
        let v = ((g as f32 - black) / (white - black)).clamp(0.0, 1.0);
        (v.powf(0.8) * 255.0).round() as u8
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 300 dpi, the size of A6: a tinted card with a dark photo and lines of text at (x, y) mm.
    fn glass(x: f32, y: f32, tall: bool, tint: u8, lid: u8) -> GrayPage {
        let (width, height) = (1240u32, 1748u32);
        let (w, h) = if tall { (CARD.1, CARD.0) } else { CARD };
        let pixels = (0..height)
            .flat_map(|py| (0..width).map(move |px| (px as f32 / 300.0 * 25.4 - x, py as f32 / 300.0 * 25.4 - y)))
            .map(|(cx, cy)| {
                if !(0.0..w).contains(&cx) || !(0.0..h).contains(&cy) {
                    lid
                } else if (5.0..25.0).contains(&cx) && (12.0..38.0).contains(&cy) {
                    70
                } else if cx > 30.0 && (cy % 6.0) < 1.0 && (cx % 3.0) < 2.0 {
                    30
                } else {
                    tint
                }
            })
            .collect();
        GrayPage { width, height, dpi: 300, pixels }
    }

    fn mm(area: Area) -> [f32; 4] {
        [area.left, area.top, area.width, area.height].map(|v| v as f32 / 300.0 * 25.4)
    }

    #[test]
    fn a_card_is_found_wherever_it_lies() {
        for (x, y, tall) in [(4.0, 4.0, false), (12.0, 30.0, false), (5.0, 6.0, true), (18.0, 50.0, false), (40.0, 9.0, true)] {
            let [left, top, width, height] = mm(find(&glass(x, y, tall, 205, 238)));
            let (w, h) = if tall { (CARD.1, CARD.0) } else { CARD };
            assert!(left <= x && left > x - 3.5 && top <= y && top > y - 3.5, "{x} {y}: found at {left} {top}");
            assert!(left + width >= x + w && width < w + 6.0, "{x} {y}: {width} wide");
            assert!(top + height >= y + h && height < h + 6.0, "{x} {y}: {height} high");
        }
    }

    #[test]
    fn a_card_that_cannot_be_told_from_the_lid_is_in_the_corner() {
        let [left, top, width, height] = mm(find(&glass(4.0, 4.0, false, 238, 238)));
        assert!(left == 0.0 && top == 0.0 && width >= 4.0 + CARD.0 && height >= 4.0 + CARD.1, "{width} {height}");
        let nothing = GrayPage { width: 1240, height: 1748, dpi: 300, pixels: vec![240; 1240 * 1748] };
        assert!(mm(find(&nothing))[2] > CARD.0);
    }

    #[test]
    fn both_sides_stand_in_the_middle_and_the_tint_is_gone() {
        let page = lay_out(
            &[cut(&glass(4.0, 4.0, false, 205, 238), false), cut(&glass(15.0, 40.0, false, 190, 238), false)],
            PaperSize::A4,
        );
        assert_eq!((page.width, page.height), (2480, 3508));
        let inked = |x: f32, y: f32| page.pixels[(y / 25.4 * 300.0) as usize * 2480 + (x / 25.4 * 300.0) as usize];
        for middle in [99.0, 198.0] {
            // Photo and tint, measured from the middle of the card.
            let (x, y) = (105.0 - CARD.0 / 2.0, middle - CARD.1 / 2.0);
            assert!(inked(x + 15.0, y + 25.0) < 120, "the photo is not where it should be");
            assert_eq!(inked(x + 28.0, y + 25.0), 255, "the tint is still there");
        }
        // The same place for either side alone: behind each other when the sheet is turned over.
        let dark = |card| {
            let page = lay_out(&[cut(&card, false)], PaperSize::A4);
            let ink: Vec<_> = (0..page.pixels.len()).filter(|i| page.pixels[*i] < 200).map(|i| (i % 2480, i / 2480)).collect();
            let (l, r) = (ink.iter().map(|p| p.0).min().unwrap(), ink.iter().map(|p| p.0).max().unwrap());
            (l, r, ink[0].1)
        };
        let (a, b) = (dark(glass(4.0, 4.0, false, 205, 238)), dark(glass(16.0, 33.0, false, 205, 238)));
        assert!(a.0.abs_diff(b.0) < 18 && a.1.abs_diff(b.1) < 18 && a.2.abs_diff(b.2) < 18, "{a:?} {b:?}");
    }

    #[test]
    fn a_side_that_lay_upside_down_is_turned_round() {
        let page = lay_out(
            &[cut(&glass(4.0, 4.0, false, 205, 238), false), cut(&glass(4.0, 4.0, false, 205, 238), true)],
            PaperSize::A4,
        );
        let inked = |x: f32, y: f32| page.pixels[(y / 25.4 * 300.0) as usize * 2480 + (x / 25.4 * 300.0) as usize];
        let photo = (15.0 - CARD.0 / 2.0, 25.0 - CARD.1 / 2.0);
        assert!(inked(105.0 + photo.0, 99.0 + photo.1) < 120 && inked(105.0 - photo.0, 99.0 - photo.1) > 200);
        assert!(inked(105.0 - photo.0, 198.0 - photo.1) < 120 && inked(105.0 + photo.0, 198.0 + photo.1) > 200);
        assert!(picture(&cut(&glass(4.0, 4.0, false, 205, 238), true)).unwrap().starts_with(&[0xFF, 0xD8]));
    }
}
