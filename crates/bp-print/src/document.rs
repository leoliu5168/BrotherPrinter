//! Opening files, laying a page out on paper, and rendering it in horizontal strips.
use crate::fonts;
use crate::GrayPage;
use bp_types::*;
use hayro::hayro_interpret::{InterpreterSettings, TransformExt};
use hayro::hayro_syntax::{DecryptionError, LoadPdfError, Pdf};
use hayro::kurbo::Affine;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::vello_cpu::{Pixmap, RasterizerSettings, RenderContext, Resources, TargetInit};
use hayro::{render_into, RenderCache, RenderSettings};
use image::metadata::Orientation;
use std::path::Path;
use std::sync::Arc;

const POINTS_PER_INCH: f64 = 72.0;
/// Unprintable border in points: left, top, right, bottom (brlaser's HWMargins).
const MARGINS: (f64, f64, f64, f64) = (8.0, 16.0, 8.0, 8.0);
/// Assumed for pictures that do not say how large they are.
const PHOTO_DPI: f64 = 300.0;
const MAX_IMAGE_SIDE: usize = 30_000;
const MAX_IMAGE_PIXELS: usize = 150_000_000;
/// A glyph edge pixel is black when at least this much of it is covered (0..=255).
const INK_THRESHOLD: u8 = 110;

pub enum Document {
    Pdf(Pdf),
    Image(Picture),
}

// ----------------------------------------------------------------- opening ---

/// From this size on a file is not read as a whole: a PDF of 200 scanned pages has half a gigabyte,
/// more than a phone gives one app, while showing or printing a page needs only that page.
const LARGE: u64 = 16 << 20;

enum Bytes {
    Read(Vec<u8>),
    Mapped(memmap2::Mmap),
}

impl Bytes {
    fn open(path: &Path) -> std::io::Result<Self> {
        let file = std::fs::File::open(path)?;
        if file.metadata()?.len() >= LARGE {
            // Safety: the file must not be cut short meanwhile. On Android it is our own copy, and
            // Windows does not let anybody do that to a mapped file.
            if let Ok(map) = unsafe { memmap2::Mmap::map(&file) } {
                return Ok(Self::Mapped(map));
            }
        }
        std::fs::read(path).map(Self::Read)
    }
}

impl std::ops::Deref for Bytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            Self::Read(data) => data,
            Self::Mapped(map) => map,
        }
    }
}

impl AsRef<[u8]> for Bytes {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

fn unsupported(detail: impl Into<String>) -> AppError {
    AppError::new(ErrorCode::UnsupportedFile, detail)
}

fn corrupt(detail: impl std::fmt::Display) -> AppError {
    AppError::new(ErrorCode::CorruptFile, detail.to_string())
}

impl Document {
    /// Decided by content, so a wrong extension does not matter. `password` is for protected PDFs.
    pub fn open(path: &Path, password: Option<&str>) -> Result<Self> {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let data = Bytes::open(path).map_err(|e| AppError::new(ErrorCode::FileAccess, format!("{name}: {e}")))?;
        let head = &data[..data.len().min(1024)];
        if head.windows(5).any(|w| w == b"%PDF-") {
            let pdf = Pdf::new_with_password(Arc::new(data), password.unwrap_or_default()).map_err(|e| match e {
                LoadPdfError::Decryption(DecryptionError::PasswordProtected) => {
                    AppError::new(ErrorCode::PasswordProtected, e.to_string())
                }
                LoadPdfError::Decryption(_) => unsupported(e.to_string()),
                LoadPdfError::Invalid => corrupt(e),
            })?;
            if pdf.pages().is_empty() {
                return Err(corrupt("PDF has no pages"));
            }
            return Ok(Self::Pdf(pdf));
        }
        if head.starts_with(&[0xFF, 0xD8]) {
            return Picture::from_jpeg(&data).map(Self::Image);
        }
        Picture::from_other(&data).map(Self::Image)
    }

    pub fn page_count(&self) -> u32 {
        match self {
            Self::Pdf(pdf) => pdf.pages().len() as u32,
            Self::Image(_) => 1,
        }
    }

    pub fn kind(&self) -> DocumentKind {
        match self {
            Self::Pdf(_) => DocumentKind::Pdf,
            Self::Image(_) => DocumentKind::Image,
        }
    }

    /// Width and height in points. `page` is 1-based.
    fn page_size(&self, page: u32) -> Result<(f64, f64)> {
        let (w, h) = match self {
            Self::Pdf(pdf) => {
                let page = pdf.pages().get(page.wrapping_sub(1) as usize).ok_or_else(|| corrupt(format!("no page {page}")))?;
                let (w, h) = page.render_dimensions();
                (f64::from(w), f64::from(h))
            }
            Self::Image(p) => (p.width as f64 * POINTS_PER_INCH / p.dpi, p.height as f64 * POINTS_PER_INCH / p.dpi),
        };
        if !(w.is_finite() && h.is_finite()) || w < 0.5 || h < 0.5 {
            return Err(corrupt(format!("page is {w} x {h} points")));
        }
        Ok((w, h))
    }
}

// ----------------------------------------------------------------- picture ---

/// Gray pixels plus strides, so that all eight orientations are only a different walk through
/// the same memory: turning a 48 megapixel photo costs nothing.
pub struct Picture {
    pixels: Vec<u8>,
    width: usize,
    height: usize,
    origin: usize,
    step_x: isize,
    step_y: isize,
    dpi: f64,
}

impl Picture {
    fn new(pixels: Vec<u8>, width: usize, height: usize, dpi: f64) -> Result<Self> {
        if width == 0 || height == 0 || pixels.len() < width * height {
            return Err(corrupt("image is cut short"));
        }
        Ok(Self { pixels, width, height, origin: 0, step_x: 1, step_y: width as isize, dpi })
    }

    pub fn from_gray(page: GrayPage) -> Result<Self> {
        let mut picture = Self::new(page.pixels, page.width as usize, page.height as usize, f64::from(page.dpi.max(1)))?;
        picture.sharpen();
        Ok(picture)
    }

    /// Scanned letters have soft edges, and the halftone screen would turn those into loose dots:
    /// thin strokes fall apart. Sharpening pushes them to solid; even tones stay as they are.
    fn sharpen(&mut self) {
        const STRENGTH: i32 = 4;
        let (w, h) = (self.width, self.height);
        // Each row blurred sideways (1 2 1), taken before the row itself is changed.
        let blur = |row: &[u8], out: &mut [i32]| {
            for x in 0..w {
                let (left, right) = (row[x.saturating_sub(1)], row[(x + 1).min(w - 1)]);
                out[x] = i32::from(left) + 2 * i32::from(row[x]) + i32::from(right);
            }
        };
        let (mut above, mut here, mut below) = (vec![0; w], vec![0; w], vec![0; w]);
        blur(&self.pixels[..w], &mut here);
        above.copy_from_slice(&here);
        for y in 0..h {
            if y + 1 < h {
                blur(&self.pixels[(y + 1) * w..(y + 2) * w], &mut below);
            } else {
                below.copy_from_slice(&here);
            }
            for (x, px) in self.pixels[y * w..(y + 1) * w].iter_mut().enumerate() {
                let v = i32::from(*px);
                let soft = (above[x] + 2 * here[x] + below[x] + 8) >> 4;
                *px = (v + STRENGTH * (v - soft)).clamp(0, 255) as u8;
            }
            std::mem::swap(&mut above, &mut here);
            std::mem::swap(&mut here, &mut below);
        }
    }

    fn check_size(width: usize, height: usize) -> Result<()> {
        if width > MAX_IMAGE_SIDE || height > MAX_IMAGE_SIDE || width * height > MAX_IMAGE_PIXELS {
            return Err(unsupported(format!("image of {width} x {height} is too large")));
        }
        Ok(())
    }

    /// Decodes straight to gray: a third of the memory, and faster than via RGB.
    fn from_jpeg(data: &[u8]) -> Result<Self> {
        use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
        let options = DecoderOptions::default()
            .set_strict_mode(false)
            .set_max_width(MAX_IMAGE_SIDE)
            .set_max_height(MAX_IMAGE_SIDE)
            .jpeg_set_out_colorspace(ColorSpace::Luma);
        let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(data), options);
        decoder.decode_headers().map_err(|e| corrupt(format!("{e:?}")))?;
        let (width, height) = decoder.dimensions().ok_or_else(|| corrupt("no image header"))?;
        Self::check_size(width, height)?;
        let orientation = decoder.exif().and_then(|exif| Orientation::from_exif_chunk(exif));
        // Print shops deliver CMYK and some programs RGB; the decoder makes gray of neither.
        let direct = matches!(decoder.input_colorspace(), Some(ColorSpace::YCbCr | ColorSpace::Luma));
        if !direct {
            decoder.set_options(options.jpeg_set_out_colorspace(ColorSpace::RGB));
        }
        let mut pixels = decoder.decode().map_err(|e| corrupt(format!("{e:?}")))?;
        if !direct {
            let count = pixels.len() / 3;
            for i in 0..count {
                let (r, g, b) = (u32::from(pixels[i * 3]), u32::from(pixels[i * 3 + 1]), u32::from(pixels[i * 3 + 2]));
                pixels[i] = ((r * 77 + g * 150 + b * 29) >> 8) as u8;
            }
            pixels.truncate(count);
            pixels.shrink_to_fit();
        }
        let mut picture = Self::new(pixels, width, height, jfif_dpi(data).unwrap_or(PHOTO_DPI))?;
        picture.orient(orientation.unwrap_or(Orientation::NoTransforms));
        Ok(picture)
    }

    fn from_other(data: &[u8]) -> Result<Self> {
        let mut reader = image::ImageReader::new(std::io::Cursor::new(data));
        let format = image::guess_format(data).map_err(|_| unsupported("not a PDF or a known image type"))?;
        reader.set_format(format);
        let (width, height) = reader.into_dimensions().map_err(image_error)?;
        Self::check_size(width as usize, height as usize)?;
        let image = image::load_from_memory_with_format(data, format).map_err(image_error)?;
        let pixels = if image.color().has_alpha() {
            // Transparent means paper.
            let la = image.into_luma_alpha8();
            la.pixels()
                .map(|p| {
                    let (v, a) = (u32::from(p.0[0]), u32::from(p.0[1]));
                    ((v * a + 255 * (255 - a) + 127) / 255) as u8
                })
                .collect()
        } else {
            image.into_luma8().into_raw()
        };
        Self::new(pixels, width as usize, height as usize, png_dpi(data).unwrap_or(PHOTO_DPI))
    }

    fn orient(&mut self, orientation: Orientation) {
        use Orientation::*;
        let (turns, mirror) = match orientation {
            NoTransforms => (0, false),
            Rotate90 => (1, false),
            Rotate180 => (2, false),
            Rotate270 => (3, false),
            FlipHorizontal => (0, true),
            FlipVertical => (2, true),
            Rotate90FlipH => (1, true),
            Rotate270FlipH => (3, true),
        };
        for _ in 0..turns {
            self.turn_clockwise();
        }
        if mirror {
            self.origin = self.at(self.width - 1, 0);
            self.step_x = -self.step_x;
        }
    }

    fn turn_clockwise(&mut self) {
        self.origin = self.at(0, self.height - 1);
        (self.step_x, self.step_y) = (-self.step_y, self.step_x);
        std::mem::swap(&mut self.width, &mut self.height);
    }

    fn at(&self, x: usize, y: usize) -> usize {
        (self.origin as isize + x as isize * self.step_x + y as isize * self.step_y) as usize
    }
}

fn image_error(e: image::ImageError) -> AppError {
    match e {
        image::ImageError::Unsupported(e) => unsupported(e.to_string()),
        image::ImageError::Limits(e) => unsupported(e.to_string()),
        e => corrupt(e),
    }
}

/// Physical size from the JFIF header; scanners fill it in, cameras write 72 or 1 for "unknown".
fn jfif_dpi(data: &[u8]) -> Option<f64> {
    let header = data.get(2..16)?;
    if header[..2] != [0xFF, 0xE0] || &header[4..9] != b"JFIF\0" {
        return None;
    }
    let density = f64::from(u16::from_be_bytes([header[12], header[13]]));
    let dpi = match header[11] {
        1 => density,
        2 => density * 2.54,
        _ => return None,
    };
    (90.0..=2400.0).contains(&dpi).then_some(dpi)
}

/// Physical size of a PNG, from its pHYs chunk (dots per metre). Our own exports carry one.
fn png_dpi(data: &[u8]) -> Option<f64> {
    let mut at = 8;
    data.starts_with(b"\x89PNG").then_some(())?;
    loop {
        let len = u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?) as usize;
        match data.get(at + 4..at + 8)? {
            b"pHYs" => {
                let chunk = data.get(at + 8..at + 17)?;
                let dpi = f64::from(u32::from_be_bytes(chunk[..4].try_into().ok()?)) * 0.0254;
                return (chunk[8] == 1 && (90.0..=2400.0).contains(&dpi)).then_some(dpi);
            }
            b"IDAT" => return None,
            _ => at = at.checked_add(len)?.checked_add(12)?,
        }
    }
}

// ------------------------------------------------------------------ layout ---

/// The printable area of a sheet as a pixel grid.
#[derive(Clone, Copy, Debug)]
pub struct Sheet {
    pub width: usize,
    pub height: usize,
    /// Bytes per line at one bit per pixel.
    pub stride: usize,
    pub dpi: u32,
    paper: (f64, f64),
}

impl Sheet {
    pub fn new(paper: PaperSize, dpi: u32) -> Self {
        let (w, h) = paper.size_tenth_mm();
        let points = |tenth_mm: u32| f64::from(tenth_mm) / 254.0 * POINTS_PER_INCH;
        let paper = (points(w), points(h));
        let px = |pt: f64| (pt * f64::from(dpi) / POINTS_PER_INCH) as usize;
        let width = px(paper.0 - MARGINS.0 - MARGINS.2);
        let height = px(paper.1 - MARGINS.1 - MARGINS.3);
        Self { width, height, stride: width.div_ceil(8), dpi, paper }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Placement {
    Fit,
    /// 100 %, centred on the paper.
    Actual,
    /// Original's corner on the paper's corner, as on the glass.
    Corner {
        zoom: f64,
    },
}

/// Where a page lands on the pixel grid: optional quarter turn, then scale, then move.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    turned: bool,
    /// Pixels per point.
    scale: f64,
    x: f64,
    y: f64,
    /// Untransformed page height in points, needed by the turn.
    page_height: f64,
}

impl Layout {
    pub fn new(document: &Document, page: u32, sheet: &Sheet, placement: Placement) -> Result<Self> {
        let (page_width, page_height) = document.page_size(page)?;
        let px_per_pt = f64::from(sheet.dpi) / POINTS_PER_INCH;
        let turned = !matches!(placement, Placement::Corner { .. }) && page_width > page_height * 1.001;
        let (w, h) = if turned { (page_height, page_width) } else { (page_width, page_height) };
        let (scale, x, y) = match placement {
            Placement::Fit => {
                let scale = (sheet.width as f64 / w).min(sheet.height as f64 / h);
                (scale, (sheet.width as f64 - w * scale) / 2.0, (sheet.height as f64 - h * scale) / 2.0)
            }
            Placement::Actual => (
                px_per_pt,
                ((sheet.paper.0 - w) / 2.0 - MARGINS.0) * px_per_pt,
                ((sheet.paper.1 - h) / 2.0 - MARGINS.1) * px_per_pt,
            ),
            Placement::Corner { zoom } => (px_per_pt * zoom, -MARGINS.0 * px_per_pt, -MARGINS.1 * px_per_pt),
        };
        Ok(Self { turned, scale, x, y, page_height })
    }

    /// The page alone, filling `max_px` on its long side.
    pub fn preview(document: &Document, page: u32, max_px: u32) -> Result<(Self, usize, usize)> {
        let (w, h) = document.page_size(page)?;
        let scale = f64::from(max_px) / w.max(h);
        let px = |pt: f64| ((pt * scale).round() as usize).clamp(1, max_px as usize);
        Ok((Self { turned: false, scale, x: 0.0, y: 0.0, page_height: h }, px(w), px(h)))
    }

    /// The border that cannot be printed is wider at the top than at the bottom. Upside down that
    /// would shift the back against the front.
    pub fn meet_the_front(&mut self, sheet: &Sheet) {
        self.y += (MARGINS.1 - MARGINS.3) * f64::from(sheet.dpi) / POINTS_PER_INCH;
    }

    fn affine(&self, top: usize) -> Affine {
        let turn = if self.turned { Affine::new([0.0, 1.0, -1.0, 0.0, self.page_height, 0.0]) } else { Affine::IDENTITY };
        Affine::translate((self.x, self.y - top as f64)) * Affine::scale(self.scale) * turn
    }
}

// --------------------------------------------------------------- rendering ---

/// Renders strips of one page into 8-bit gray, top to bottom.
pub trait Strips {
    /// Fills `out` (`width` pixels per line) starting at line `top`.
    fn render(&mut self, top: usize, out: &mut [u8]);
    /// How many lines to ask for at once.
    fn preferred_lines(&self) -> usize;
}

/// An empty side.
pub struct Blank;

impl Strips for Blank {
    fn render(&mut self, _top: usize, out: &mut [u8]) {
        out.fill(255);
    }
    fn preferred_lines(&self) -> usize {
        512
    }
}

pub fn strips<'a>(document: &'a mut Document, page: u32, layout: Layout, width: usize, crisp: bool) -> Box<dyn Strips + 'a> {
    match document {
        Document::Pdf(pdf) => Box::new(PdfStrips {
            pdf,
            index: page as usize - 1,
            layout,
            width,
            crisp,
            cache: RenderCache::new(),
            settings: InterpreterSettings { font_resolver: fonts::resolver(), ..Default::default() },
            resources: Resources::default(),
            surface: None,
            lines: 512,
        }),
        Document::Image(picture) => Box::new(PictureStrips::new(picture, layout, width)),
    }
}

struct PdfStrips<'a> {
    pdf: &'a Pdf,
    index: usize,
    layout: Layout,
    width: usize,
    /// Hard edges for the printer, smooth ones for the screen.
    crisp: bool,
    /// Per page on purpose: hayro's cache only ever grows.
    cache: RenderCache<'a>,
    settings: InterpreterSettings,
    resources: Resources,
    surface: Option<(RenderContext, Pixmap)>,
    lines: usize,
}

impl Strips for PdfStrips<'_> {
    fn preferred_lines(&self) -> usize {
        self.lines
    }

    fn render(&mut self, top: usize, out: &mut [u8]) {
        let started = std::time::Instant::now();
        let lines = out.len() / self.width;
        let size = (self.width as u16, lines as u16);
        if self.surface.as_ref().is_none_or(|(c, _)| (c.width(), c.height()) != size) {
            self.surface = Some((RenderContext::new(size.0, size.1), Pixmap::new(size.0, size.1)));
        }
        let Some((context, pixmap)) = &mut self.surface else { return };
        context.reset();
        let page = &self.pdf.pages()[self.index];
        let render = RenderSettings {
            force_image_interpolation: true,
            aliasing_threshold: self.crisp.then_some(INK_THRESHOLD),
            hinting: true,
            glyph_caching: !self.crisp,
        };
        let transform = self.layout.affine(top) * page.initial_transform(true).to_kurbo();
        render_into(page, &self.cache, &self.settings, &render, context, transform);
        context.flush();
        let target = RasterizerSettings { target_init: TargetInit::Clear(WHITE), ..Default::default() };
        context.render_with(&mut *pixmap, &mut self.resources, target);
        for (gray, px) in out.iter_mut().zip(pixmap.data_as_u8_slice().chunks_exact(4)) {
            *gray = ((u32::from(px[0]) * 77 + u32::from(px[1]) * 150 + u32::from(px[2]) * 29) >> 8) as u8;
        }
        // Every strip interprets the whole page again. For very complex drawings that dominates,
        // so spend memory on fewer, taller strips.
        if top == 0 && started.elapsed().as_millis() > 400 {
            self.lines = 2048;
            self.surface = None;
        }
    }
}

struct PictureStrips<'a> {
    picture: &'a Picture,
    layout: Layout,
    /// Destination pixels per source pixel.
    zoom: f64,
    columns: Vec<Tap>,
    sums: Vec<u32>,
}

/// Source samples for one destination pixel: either an average over `from..to`, or a blend of
/// `from` and `to` when enlarging.
#[derive(Clone, Copy)]
enum Tap {
    Outside,
    Average { from: usize, to: usize },
    Blend { from: usize, to: usize, weight: u32 },
}

impl Tap {
    fn new(dest: usize, offset: f64, zoom: f64, len: usize) -> Self {
        let centre = (dest as f64 + 0.5 - offset) / zoom;
        if centre < 0.0 || centre >= len as f64 {
            return Tap::Outside;
        }
        if zoom >= 1.0 {
            let at = (centre - 0.5).max(0.0);
            let from = at as usize;
            Tap::Blend { from, to: (from + 1).min(len - 1), weight: ((at - from as f64) * 256.0) as u32 }
        } else {
            let half = 0.5 / zoom;
            let from = (centre - half).round().max(0.0) as usize;
            let to = ((centre + half).round() as usize).clamp(from + 1, len.max(from + 1));
            Tap::Average { from: from.min(len - 1), to: to.min(len) }
        }
    }
}

impl<'a> PictureStrips<'a> {
    fn new(picture: &'a mut Picture, layout: Layout, width: usize) -> Self {
        if layout.turned {
            picture.turn_clockwise();
        }
        let picture = &*picture;
        let zoom = layout.scale * POINTS_PER_INCH / picture.dpi;
        let columns = (0..width).map(|x| Tap::new(x, layout.x, zoom, picture.width)).collect();
        Self { picture, layout, zoom, columns, sums: vec![0; picture.width] }
    }
}

impl Strips for PictureStrips<'_> {
    fn preferred_lines(&self) -> usize {
        256
    }

    fn render(&mut self, top: usize, out: &mut [u8]) {
        let p = self.picture;
        for (i, line) in out.chunks_exact_mut(self.columns.len()).enumerate() {
            // First combine source rows, then columns.
            let add_row = |sums: &mut [u32], y: usize, weight: u32| {
                let mut at = p.at(0, y) as isize;
                for s in sums.iter_mut() {
                    *s += u32::from(p.pixels[at as usize]) * weight;
                    at += p.step_x;
                }
            };
            self.sums.fill(0);
            let divisor = match Tap::new(top + i, self.layout.y, self.zoom, p.height) {
                Tap::Outside => {
                    line.fill(255);
                    continue;
                }
                Tap::Average { from, to } => {
                    (from..to).for_each(|y| add_row(&mut self.sums, y, 1));
                    (to - from) as u32
                }
                Tap::Blend { from, to, weight } => {
                    add_row(&mut self.sums, from, 256 - weight);
                    add_row(&mut self.sums, to, weight);
                    256
                }
            };
            for (out, tap) in line.iter_mut().zip(&self.columns) {
                *out = match *tap {
                    Tap::Outside => 255,
                    Tap::Average { from, to } => {
                        let sum: u64 = self.sums[from..to].iter().map(|v| u64::from(*v)).sum();
                        let n = u64::from(divisor) * (to - from) as u64;
                        ((sum + n / 2) / n) as u8
                    }
                    Tap::Blend { from, to, weight } => {
                        let v = self.sums[from] * (256 - weight) + self.sums[to] * weight;
                        ((v + divisor * 128) / (divisor * 256)) as u8
                    }
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 4 x 2:  0 1 2 3 / 4 5 6 7 (times 10)
    fn picture() -> Picture {
        Picture::new((0..8).map(|v| v * 10).collect(), 4, 2, 72.0).unwrap()
    }

    fn rows(p: &Picture) -> Vec<Vec<u8>> {
        (0..p.height).map(|y| (0..p.width).map(|x| p.pixels[p.at(x, y)] / 10).collect()).collect()
    }

    #[test]
    fn orientations() {
        let check = |o, want: &[&[u8]]| {
            let mut p = picture();
            p.orient(o);
            assert_eq!(rows(&p), want, "{o:?}");
        };
        check(Orientation::NoTransforms, &[&[0, 1, 2, 3], &[4, 5, 6, 7]]);
        check(Orientation::Rotate90, &[&[4, 0], &[5, 1], &[6, 2], &[7, 3]]);
        check(Orientation::Rotate180, &[&[7, 6, 5, 4], &[3, 2, 1, 0]]);
        check(Orientation::Rotate270, &[&[3, 7], &[2, 6], &[1, 5], &[0, 4]]);
        check(Orientation::FlipHorizontal, &[&[3, 2, 1, 0], &[7, 6, 5, 4]]);
        check(Orientation::FlipVertical, &[&[4, 5, 6, 7], &[0, 1, 2, 3]]);
        // image: "rotate by 90 degrees clockwise and flip horizontally" = transpose
        check(Orientation::Rotate90FlipH, &[&[0, 4], &[1, 5], &[2, 6], &[3, 7]]);
        check(Orientation::Rotate270FlipH, &[&[7, 3], &[6, 2], &[5, 1], &[4, 0]]);
    }

    #[test]
    fn a4_sheet_matches_the_reference_driver() {
        let s = Sheet::new(PaperSize::A4, 600);
        assert_eq!((s.width, s.height, s.stride), (4827, 6815, 604));
        let s = Sheet::new(PaperSize::A4, 1200);
        assert_eq!(s.stride, 1207);
    }

    #[test]
    fn scaling_keeps_flat_areas_and_the_surroundings_white() {
        for (w, h, dpi) in [(400, 300, 300), (3000, 4000, 300), (50, 60, 72)] {
            let page = GrayPage { width: w, height: h, dpi, pixels: vec![100; (w * h) as usize] };
            let mut doc = Document::Image(Picture::from_gray(page).unwrap());
            let sheet = Sheet::new(PaperSize::A4, 600);
            let layout = Layout::new(&doc, 1, &sheet, Placement::Fit).unwrap();
            let mut s = strips(&mut doc, 1, layout, sheet.width, true);
            let mut out = vec![0; sheet.width * 64];
            for top in (0..sheet.height).step_by(64) {
                s.render(top, &mut out);
                assert!(out.iter().all(|v| *v == 100 || *v == 255));
            }
        }
    }
}
