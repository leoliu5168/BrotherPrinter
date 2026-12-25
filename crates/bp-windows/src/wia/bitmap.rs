//! Turns the bitmap that every WIA driver can deliver into a JPEG, a strip at a time: an A4 page in
//! colour at 600 dpi is 100 MB as a bitmap.
use bp_types::*;
use jpeg_encoder::{rgb_to_ycbcr, Density, Encoder, ImageBuffer, JpegColorType};
use std::cell::RefCell;
use std::fs::File;
use std::io::{BufWriter, Error, Read, Seek, SeekFrom};
use std::path::Path;

/// Rows read from the file at once.
const STRIP: u32 = 64;

#[derive(Debug, PartialEq)]
struct Layout {
    width: u32,
    height: u32,
    bits: u16,
    top_down: bool,
    /// Where the pixels start.
    offset: u64,
    /// Bytes per row, padded to four.
    stride: usize,
    /// RGB. Empty above 8 bits per pixel.
    palette: Vec<[u8; 3]>,
}

/// `head` is the start of the file, `size` all of it.
fn layout(head: &[u8], size: u64) -> Result<Layout, &'static str> {
    let u16_at = |at: usize| head.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32_at = |at: usize| head.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let field = |at| u32_at(at).ok_or("incomplete header");

    if !head.starts_with(b"BM") {
        return Err("not a bitmap");
    }
    let (offset, info) = (field(10)?, field(14)?);
    let (width, height) = (field(18)? as i32, field(22)? as i32);
    let bits = u16_at(28).ok_or("incomplete header")?;
    // 3 is "bit fields": 32 bits in the usual order in practice.
    if info < 40 || !matches!(field(30)?, 0 | 3) || !matches!(bits, 1 | 8 | 24 | 32) {
        return Err("unsupported kind of bitmap");
    }
    if !(1..=0xFFFF).contains(&width) {
        return Err("unusable width");
    }
    let palette = if bits <= 8 {
        let most = 1usize << bits;
        let used = match field(46)? as usize {
            0 => most,
            n => n.min(most),
        };
        let start = 14 + info as usize;
        let colors = head.get(start..start + used * 4).ok_or("incomplete palette")?;
        colors.chunks_exact(4).map(|c| [c[2], c[1], c[0]]).collect()
    } else {
        Vec::new()
    };
    let stride = (width as usize * usize::from(bits)).div_ceil(32) * 4;
    // A driver that does not know the length in advance leaves the height at zero.
    let rows = size.saturating_sub(u64::from(offset)) / stride as u64;
    let declared = if height == 0 { u64::MAX } else { u64::from(height.unsigned_abs()) };
    let available = declared.min(rows).min(0xFFFF) as u32;
    if available == 0 {
        return Err("no pixels");
    }
    Ok(Layout { width: width as u32, height: available, bits, top_down: height < 0, offset: offset.into(), stride, palette })
}

struct Rows {
    layout: Layout,
    gray: bool,
    /// Steepens the step between ink and paper.
    text: bool,
    source: RefCell<Source>,
}

struct Source {
    file: File,
    strip: Vec<u8>,
    /// Number of the strip in `strip`.
    loaded: Option<u32>,
    /// Encoding goes on after a read error, which is reported at the end.
    failure: Option<Error>,
}

impl Rows {
    /// Calls `pixel` with the RGB value of each pixel of a row, counted from the top.
    fn each(&self, y: u32, mut pixel: impl FnMut([u8; 3])) {
        let Layout { width, height, bits, stride, ref palette, .. } = self.layout;
        let row = if self.layout.top_down { y } else { height - 1 - y };
        let mut source = self.source.borrow_mut();
        source.load(row / STRIP, &self.layout);
        let start = (row % STRIP) as usize * stride;
        let data = &source.strip[start..start + stride];
        let color = |index: u8| palette.get(usize::from(index)).copied().unwrap_or([255; 3]);
        match bits {
            1 => (0..width as usize).for_each(|x| pixel(color(data[x / 8] >> (7 - x % 8) & 1))),
            8 => data[..width as usize].iter().for_each(|i| pixel(color(*i))),
            _ => data.chunks_exact(usize::from(bits / 8)).take(width as usize).for_each(|p| pixel([p[2], p[1], p[0]])),
        }
    }
}

impl Source {
    fn load(&mut self, strip: u32, layout: &Layout) {
        if self.loaded == Some(strip) {
            return;
        }
        self.loaded = Some(strip);
        let first = strip * STRIP;
        let rows = STRIP.min(layout.height - first) as usize;
        self.strip.clear();
        self.strip.resize(rows * layout.stride, 255);
        let start = layout.offset + u64::from(first) * layout.stride as u64;
        let read = self.file.seek(SeekFrom::Start(start)).and_then(|_| self.file.read_exact(&mut self.strip));
        if let Err(e) = read {
            self.failure.get_or_insert(e);
        }
    }
}

impl ImageBuffer for &Rows {
    fn get_jpeg_color_type(&self) -> JpegColorType {
        if self.gray {
            JpegColorType::Luma
        } else {
            JpegColorType::Ycbcr
        }
    }
    fn width(&self) -> u16 {
        self.layout.width as u16
    }
    fn height(&self) -> u16 {
        self.layout.height as u16
    }
    fn fill_buffers(&self, y: u16, buffers: &mut [Vec<u8>; 4]) {
        self.each(y.into(), |[r, g, b]| {
            if self.gray {
                let luma = ((u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114 + 500) / 1000) as i32;
                let luma = if self.text { ((luma - 96) * 255 / 80).clamp(0, 255) } else { luma };
                buffers[0].push(luma as u8);
            } else {
                let (y, cb, cr) = rgb_to_ycbcr(r, g, b);
                buffers[0].push(y);
                buffers[1].push(cb);
                buffers[2].push(cr);
            }
        });
    }
}

/// Returns width and height.
pub fn to_jpeg(bitmap: &Path, jpeg: &Path, color: ScanColor, dpi: u16) -> Result<(u32, u32)> {
    let disk = |e: Error| AppError::new(ErrorCode::FileAccess, format!("scanned page: {e}"));
    let mut file = File::open(bitmap).map_err(disk)?;
    let size = file.metadata().map_err(disk)?.len();
    let mut head = Vec::new();
    (&mut file).take(4096).read_to_end(&mut head).map_err(disk)?;
    let layout = layout(&head, size)
        .map_err(|e| AppError::new(ErrorCode::Protocol, format!("the driver delivered no usable image: {e}, {size} bytes")))?;
    let (width, height) = (layout.width, layout.height);

    let gray_palette = !layout.palette.is_empty() && layout.palette.iter().all(|[r, g, b]| r == g && g == b);
    let text = color == ScanColor::BlackWhite;
    let source = Source { file, strip: Vec::new(), loaded: None, failure: None };
    let rows = Rows { gray: color != ScanColor::Color || gray_palette, text, layout, source: RefCell::new(source) };
    // The same qualities as for direct scans.
    let quality = match color {
        ScanColor::Color => 88,
        ScanColor::Gray => 85,
        ScanColor::BlackWhite => 70,
    };
    let out = BufWriter::with_capacity(256 << 10, File::create(jpeg).map_err(disk)?);
    let mut encoder = Encoder::new(out, quality);
    encoder.set_density(Density::Inch { x: dpi, y: dpi });
    let encoded = encoder.encode_image(&rows).map_err(|e| disk(Error::other(e.to_string())));
    let failure = rows.source.borrow_mut().failure.take();
    match failure.map(disk).or(encoded.err()) {
        None => Ok((width, height)),
        Some(e) => {
            let _ = std::fs::remove_file(jpeg);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bitmap whose rows are given from the top. `height` goes into the header as it is.
    fn bitmap(width: i32, height: i32, bits: u16, palette: &[[u8; 3]], rows: &[Vec<u8>]) -> Vec<u8> {
        let offset = 54 + palette.len() * 4;
        let mut file = b"BM".to_vec();
        file.extend([0; 8]);
        file.extend((offset as u32).to_le_bytes());
        file.extend(40u32.to_le_bytes());
        file.extend(width.to_le_bytes());
        file.extend(height.to_le_bytes());
        file.extend(1u16.to_le_bytes());
        file.extend(bits.to_le_bytes());
        file.extend([0; 16]);
        file.extend((palette.len() as u32).to_le_bytes());
        file.extend([0; 4]);
        palette.iter().for_each(|[r, g, b]| file.extend([*b, *g, *r, 0]));
        let stride = (width as usize * usize::from(bits)).div_ceil(32) * 4;
        let mut write = |row: &Vec<u8>| {
            file.extend(row);
            file.resize(file.len() + stride - row.len(), 0);
        };
        if height < 0 {
            rows.iter().for_each(&mut write);
        } else {
            rows.iter().rev().for_each(&mut write);
        }
        file
    }

    struct Folder(std::path::PathBuf);
    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("bp-bitmap-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Decoded pixels, width, height, channels.
    fn convert(name: &str, file: &[u8], color: ScanColor) -> Result<(Vec<u8>, u32, u32, usize)> {
        let dir = Folder::new(name);
        let (source, target) = (dir.0.join("a.bmp"), dir.0.join("a.jpg"));
        std::fs::write(&source, file).unwrap();
        let (width, height) = to_jpeg(&source, &target, color, 300)?;
        let mut decoder = jpeg_decoder::Decoder::new(File::open(&target).unwrap());
        let pixels = decoder.decode().unwrap();
        let info = decoder.info().unwrap();
        assert_eq!((u32::from(info.width), u32::from(info.height)), (width, height));
        let jpeg = std::fs::read(&target).unwrap();
        assert_eq!(jpeg[13..18], [1, 1, 44, 1, 44], "300 dpi in the header");
        Ok((pixels, width, height, info.pixel_format.pixel_bytes()))
    }

    fn close(actual: &[u8], expected: &[u8]) -> bool {
        actual.iter().zip(expected).all(|(a, e)| a.abs_diff(*e) < 12)
    }

    #[test]
    fn colour_page_keeps_its_orientation_across_strips() {
        // Red above, blue below; 200 rows are more than three strips. Odd width: padded rows.
        let row = |y: usize| if y < 104 { [0, 0, 255] } else { [255, 0, 0] }.repeat(33);
        let rows: Vec<_> = (0..200).map(row).collect();
        for (name, height) in [("up", 200), ("down", -200)] {
            let (pixels, w, h, channels) = convert(name, &bitmap(33, height, 24, &[], &rows), ScanColor::Color).unwrap();
            assert_eq!((w, h, channels), (33, 200, 3));
            let at = |x: usize, y: usize| &pixels[(y * 33 + x) * 3..][..3];
            assert!(close(at(3, 3), &[255, 0, 0]) && close(at(30, 90), &[255, 0, 0]), "{:?}", at(3, 3));
            assert!(close(at(3, 120), &[0, 0, 255]) && close(at(30, 199), &[0, 0, 255]), "{:?}", at(3, 120));
        }
    }

    #[test]
    fn gray_and_black_white_become_gray_pages() {
        let ramp: Vec<[u8; 3]> = (0..=255).map(|v| [v; 3]).collect();
        let rows = vec![[vec![40; 16], vec![200; 16]].concat(); 16];
        let file = bitmap(32, 16, 8, &ramp, &rows);
        let (pixels, .., channels) = convert("gray", &file, ScanColor::Gray).unwrap();
        assert_eq!(channels, 1);
        assert!(pixels[2].abs_diff(40) < 6 && pixels[29].abs_diff(200) < 6);
        // A gray palette stays gray even when colour was asked for.
        assert_eq!(convert("gray2", &file, ScanColor::Color).unwrap().3, 1);
        // Text: clean ink and paper.
        let (pixels, ..) = convert("text", &file, ScanColor::BlackWhite).unwrap();
        assert!(pixels[2] < 8 && pixels[29] > 247);

        // One bit per pixel; which index is white is up to the palette.
        let rows = vec![vec![0xFF, 0x00, 0xFF]; 16];
        let (pixels, w, ..) = convert("bits", &bitmap(20, 16, 1, &[[255; 3], [0; 3]], &rows), ScanColor::BlackWhite).unwrap();
        assert_eq!(w, 20);
        assert!(pixels[2] < 8 && pixels[12] > 247 && pixels[19] < 40, "{:?}", &pixels[..20]);
        // Colour data for a gray page.
        let red = vec![[0u8, 0, 255, 0].repeat(16); 8];
        let (pixels, .., channels) = convert("red", &bitmap(16, 8, 32, &[], &red), ScanColor::Gray).unwrap();
        assert_eq!(channels, 1);
        assert!(pixels[20].abs_diff(76) < 6);
    }

    #[test]
    fn incomplete_files_are_cut_or_refused() {
        let rows = vec![[7u8; 12].to_vec(); 10];
        let whole = bitmap(4, 10, 24, &[], &rows);
        let (.., height, _) = convert("cut", &whole[..whole.len() - 30], ScanColor::Color).unwrap();
        assert_eq!(height, 7);
        // Length not known in advance.
        assert_eq!(convert("endless", &bitmap(4, 0, 24, &[], &rows), ScanColor::Color).unwrap().2, 10);

        for (name, broken) in [("none", &b""[..]), ("text", b"no image"), ("header", &whole[..40]), ("empty", &whole[..54])] {
            assert_eq!(convert(name, broken, ScanColor::Color).unwrap_err().code, ErrorCode::Protocol, "{name}");
        }
        let mut huge = whole.clone();
        huge[18..22].copy_from_slice(&i32::MAX.to_le_bytes());
        assert_eq!(convert("huge", &huge, ScanColor::Color).unwrap_err().code, ErrorCode::Protocol);
    }
}
