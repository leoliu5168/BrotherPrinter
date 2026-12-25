//! Scanned pages: bookkeeping, thumbnails, lossless rotation, decoding for copies.
use crate::{file_error, lock};
use bp_types::*;
use jpeg_decoder::PixelFormat;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub struct Pages {
    dir: PathBuf,
    list: Mutex<Vec<ScannedPage>>,
    pub turning: tokio::sync::Mutex<()>,
}

impl Pages {
    pub fn new(dir: PathBuf) -> Self {
        let _ = std::fs::remove_dir_all(&dir);
        Self { dir, list: Mutex::default(), turning: tokio::sync::Mutex::default() }
    }

    pub fn dir(&self) -> Result<PathBuf> {
        std::fs::create_dir_all(&self.dir).map_err(|e| file_error(&self.dir, &e))?;
        Ok(self.dir.clone())
    }

    pub fn add(&self, pages: &[ScannedPage]) {
        lock(&self.list).extend_from_slice(pages);
    }

    pub fn get(&self, id: &str) -> Result<ScannedPage> {
        lock(&self.list).iter().find(|p| p.id == id).cloned().ok_or_else(|| unknown(id))
    }

    /// In the order asked for, which is the order the user arranged.
    pub fn get_all(&self, ids: &[String]) -> Result<Vec<ScannedPage>> {
        if ids.is_empty() {
            return Err(AppError::new(ErrorCode::Internal, "no pages given"));
        }
        ids.iter().map(|id| self.get(id)).collect()
    }

    pub fn swap_sides(&self, id: &str) -> Result<ScannedPage> {
        let mut list = lock(&self.list);
        let page = list.iter_mut().find(|p| p.id == id).ok_or_else(|| unknown(id))?;
        std::mem::swap(&mut page.width, &mut page.height);
        Ok(page.clone())
    }

    pub fn remove(&self, id: &str) -> Result<()> {
        let mut list = lock(&self.list);
        let at = list.iter().position(|p| p.id == id).ok_or_else(|| unknown(id))?;
        let page = list.remove(at);
        let _ = std::fs::remove_file(page.path);
        Ok(())
    }
}

fn unknown(id: &str) -> AppError {
    AppError::new(ErrorCode::FileAccess, format!("no scanned page {id}"))
}

fn corrupt(e: impl std::fmt::Display) -> AppError {
    AppError::new(ErrorCode::CorruptFile, e.to_string())
}

// ------------------------------------------------------------ orientation ---

/// APP1 with a single big-endian IFD0 entry: Orientation (0x0112), SHORT, count 1.
const EXIF: [u8; 36] = [
    0xFF, 0xE1, 0x00, 0x22, b'E', b'x', b'i', b'f', 0, 0, //
    b'M', b'M', 0, 42, 0, 0, 0, 8, // TIFF header, IFD0 at 8
    0, 1, 0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 1, 0, 0, // one entry, value 1
    0, 0, 0, 0, // no next IFD
];
/// Offset of the orientation value inside EXIF.
const VALUE: usize = 29;
const SOI: usize = 2;

fn next_clockwise(orientation: u8) -> u8 {
    match orientation {
        6 => 3,
        3 => 8,
        8 => 1,
        _ => 6,
    }
}

/// Only our own tag is recognised; pages come from the scanner, which writes none.
fn read_orientation(file: &mut File) -> std::io::Result<Option<u8>> {
    let mut head = [0u8; SOI + EXIF.len()];
    file.seek(SeekFrom::Start(0))?;
    if file.read_exact(&mut head).is_err() {
        return Ok(None);
    }
    let tag = &head[SOI..];
    let ours = tag[..VALUE] == EXIF[..VALUE] && tag[VALUE + 1..] == EXIF[VALUE + 1..];
    Ok(ours.then_some(tag[VALUE]))
}

pub fn rotate_clockwise(path: &Path) -> Result<()> {
    let run = || -> std::io::Result<()> {
        let mut file = File::options().read(true).write(true).open(path)?;
        if let Some(now) = read_orientation(&mut file)? {
            file.seek(SeekFrom::Start((SOI + VALUE) as u64))?;
            return file.write_all(&[next_clockwise(now)]);
        }
        let mut tag = EXIF;
        tag[VALUE] = next_clockwise(1);
        let tmp = path.with_extension("rot");
        let mut out = File::create(&tmp)?;
        out.write_all(&[0xFF, 0xD8])?;
        out.write_all(&tag)?;
        file.seek(SeekFrom::Start(SOI as u64))?;
        std::io::copy(&mut file, &mut out)?;
        drop((file, out));
        std::fs::rename(&tmp, path)
    };
    run().map_err(|e| file_error(path, &e))
}

// --------------------------------------------------------------- decoding ---

struct Pixels {
    width: usize,
    height: usize,
    /// 1 or 3
    channels: usize,
    data: Vec<u8>,
}

/// Decodes at the smallest DCT scale that still covers `max_px`, so that a thumbnail of a
/// 600 dpi colour page never needs the 100 MB full image.
fn decode(path: &Path, max_px: Option<u32>) -> Result<Pixels> {
    let file = File::open(path).map_err(|e| file_error(path, &e))?;
    let mut decoder = jpeg_decoder::Decoder::new(BufReader::new(file));
    decoder.read_info().map_err(corrupt)?;
    let info = decoder.info().ok_or_else(|| corrupt("no image header"))?;
    let (mut w, mut h) = (info.width, info.height);
    if let Some(max) = max_px {
        let long = u32::from(w.max(h));
        let scale = |side: u16| ((u64::from(side) * u64::from(max)).div_ceil(u64::from(long.max(1)))).min(65535) as u16;
        if long > max {
            (w, h) = decoder.scale(scale(w), scale(h)).map_err(corrupt)?;
        }
    }
    let data = decoder.decode().map_err(corrupt)?;
    let channels = match info.pixel_format {
        PixelFormat::L8 => 1,
        PixelFormat::RGB24 => 3,
        other => return Err(corrupt(format!("unexpected pixel format {other:?}"))),
    };
    let (width, height) = (usize::from(w), usize::from(h));
    if width == 0 || height == 0 || data.len() < width * height * channels {
        return Err(corrupt("image is cut short"));
    }
    Ok(Pixels { width, height, channels, data })
}

/// Box filter down to `max_px` on the long side.
fn shrink(src: Pixels, max_px: usize) -> Pixels {
    let long = src.width.max(src.height);
    if long <= max_px {
        return src;
    }
    let width = (src.width * max_px / long).max(1);
    let height = (src.height * max_px / long).max(1);
    let c = src.channels;
    let mut data = Vec::with_capacity(width * height * c);
    for y in 0..height {
        let (y0, y1) = (y * src.height / height, ((y + 1) * src.height).div_ceil(height));
        for x in 0..width {
            let (x0, x1) = (x * src.width / width, ((x + 1) * src.width).div_ceil(width));
            let mut sum = [0u32; 3];
            for row in y0..y1 {
                let line = &src.data[(row * src.width + x0) * c..(row * src.width + x1) * c];
                for px in line.chunks_exact(c) {
                    for (s, v) in sum.iter_mut().zip(px) {
                        *s += u32::from(*v);
                    }
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u32;
            data.extend(sum[..c].iter().map(|s| ((s + n / 2) / n) as u8));
        }
    }
    Pixels { width, height, channels: c, data }
}

fn turn(src: Pixels, orientation: u8) -> Pixels {
    let (w, h, c) = (src.width, src.height, src.channels);
    // Source pixel index for the destination pixel (x, y).
    let from: Box<dyn Fn(usize, usize) -> usize> = match orientation {
        6 => Box::new(move |x, y| (h - 1 - x) * w + y),
        3 => Box::new(move |x, y| (h - 1 - y) * w + (w - 1 - x)),
        8 => Box::new(move |x, y| x * w + (w - 1 - y)),
        _ => return src,
    };
    let (width, height) = if orientation == 3 { (w, h) } else { (h, w) };
    let mut data = Vec::with_capacity(src.data.len());
    for y in 0..height {
        for x in 0..width {
            let i = from(x, y) * c;
            data.extend_from_slice(&src.data[i..i + c]);
        }
    }
    Pixels { width, height, channels: c, data }
}

pub fn thumbnail(path: &Path, max_px: u32) -> Result<Vec<u8>> {
    let orientation = File::open(path).and_then(|mut f| read_orientation(&mut f)).map_err(|e| file_error(path, &e))?.unwrap_or(1);
    let image = turn(shrink(decode(path, Some(max_px))?, max_px as usize), orientation);
    let color = if image.channels == 1 { jpeg_encoder::ColorType::Luma } else { jpeg_encoder::ColorType::Rgb };
    let mut out = Vec::with_capacity(64 * 1024);
    jpeg_encoder::Encoder::new(&mut out, 82)
        .encode(&image.data, image.width as u16, image.height as u16, color)
        .map_err(|e| AppError::new(ErrorCode::Internal, e.to_string()))?;
    Ok(out)
}

pub fn decode_gray(path: &Path, dpi: u16) -> Result<bp_print::GrayPage> {
    let image = decode(path, None)?;
    let mut pixels = image.data;
    if image.channels == 3 {
        // Rec. 601 luma, in place.
        let n = image.width * image.height;
        for i in 0..n {
            let (r, g, b) = (u32::from(pixels[i * 3]), u32::from(pixels[i * 3 + 1]), u32::from(pixels[i * 3 + 2]));
            pixels[i] = ((r * 299 + g * 587 + b * 114 + 500) / 1000) as u8;
        }
        pixels.truncate(n);
        pixels.shrink_to_fit();
    }
    Ok(bp_print::GrayPage { width: image.width as u32, height: image.height as u32, dpi, pixels })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 40 x 20: left half black, right half white, plus a grey top-left corner block.
    fn sample(dir: &Path) -> PathBuf {
        let mut px = Vec::new();
        for y in 0..20 {
            for x in 0..40 {
                px.push(if x < 8 && y < 8 {
                    128
                } else if x < 20 {
                    0
                } else {
                    255
                });
            }
        }
        let path = dir.join("sample.jpg");
        jpeg_encoder::Encoder::new_file(&path, 95).unwrap().encode(&px, 40, 20, jpeg_encoder::ColorType::Luma).unwrap();
        path
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bp-engine-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn open(jpeg: &[u8]) -> (usize, usize, Vec<u8>) {
        let mut d = jpeg_decoder::Decoder::new(jpeg);
        let px = d.decode().unwrap();
        let i = d.info().unwrap();
        (i.width.into(), i.height.into(), px)
    }

    fn near(v: u8, want: u8) -> bool {
        v.abs_diff(want) < 24
    }

    #[test]
    fn four_turns_are_identity_and_each_is_clockwise() {
        let dir = temp("rotate");
        let path = sample(&dir);
        let original = std::fs::read(&path).unwrap();

        rotate_clockwise(&path).unwrap();
        let (w, h, px) = open(&thumbnail(&path, 100).unwrap());
        assert_eq!((w, h), (20, 40));
        // Clockwise: the old left edge (black) is now the top, the grey corner is top right.
        assert!(near(px[10 * w + 3], 0));
        assert!(near(px[35 * w + 10], 255));
        assert!(near(px[3 * w + 16], 128));

        rotate_clockwise(&path).unwrap();
        let (w, h, px) = open(&thumbnail(&path, 100).unwrap());
        assert_eq!((w, h), (40, 20));
        assert!(near(px[10 * w + 5], 255));
        assert!(near(px[16 * w + 36], 128));

        rotate_clockwise(&path).unwrap();
        let (w, _, px) = open(&thumbnail(&path, 100).unwrap());
        assert!(near(px[36 * w + 3], 128));

        rotate_clockwise(&path).unwrap();
        assert_eq!(
            open(&thumbnail(&path, 100).unwrap()),
            open(&{
                let p = sample(&temp("fresh"));
                thumbnail(&p, 100).unwrap()
            })
        );
        // Pixel data is untouched: the original stream follows the tag byte for byte.
        let turned = std::fs::read(&path).unwrap();
        assert_eq!(turned[SOI + EXIF.len()..], original[SOI..]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn thumbnails_respect_the_limit() {
        let dir = temp("thumb");
        let path = dir.join("big.jpg");
        let px = vec![200u8; 1200 * 1700 * 3];
        jpeg_encoder::Encoder::new_file(&path, 80).unwrap().encode(&px, 1200, 1700, jpeg_encoder::ColorType::Rgb).unwrap();
        for max in [16, 100, 333, 1700, 4096] {
            let (w, h, _) = open(&thumbnail(&path, max).unwrap());
            assert!(w.max(h) <= max as usize, "{w}x{h} > {max}");
            assert!((w as f32 / h as f32 - 1200.0 / 1700.0).abs() < 0.06);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn damaged_files_are_errors() {
        let dir = temp("bad");
        for (name, bytes) in [("empty", &b""[..]), ("junk", b"not a jpeg at all"), ("soi", b"\xFF\xD8\xFF")] {
            let path = dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            assert_eq!(thumbnail(&path, 100).unwrap_err().code, ErrorCode::CorruptFile);
        }
        assert_eq!(thumbnail(&dir.join("missing"), 100).unwrap_err().code, ErrorCode::FileAccess);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
