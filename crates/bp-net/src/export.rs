//! Scanned pages to PDF, JPG or PNG.
use bp_types::*;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

fn disk(path: &Path, e: std::io::Error) -> AppError {
    AppError::new(ErrorCode::FileAccess, format!("{}: {e}", path.file_name().unwrap_or_default().to_string_lossy()))
}

/// Returns the files written.
pub fn export(pages: &[ScannedPage], format: ExportFormat, dest: &Path) -> Result<Vec<PathBuf>> {
    if pages.is_empty() {
        return Err(AppError::new(ErrorCode::Internal, "no pages given"));
    }
    if format == ExportFormat::Pdf {
        write_whole(dest, |out| pdf(pages, out))?;
        return Ok(vec![dest.to_path_buf()]);
    }
    let mut written = Vec::new();
    for (i, page) in pages.iter().enumerate() {
        let path = if pages.len() == 1 { dest.to_path_buf() } else { numbered(dest, i + 1) };
        write_whole(&path, |out| match format {
            ExportFormat::Png => png(page, out),
            _ => {
                let mut file = File::open(&page.path)?;
                std::io::copy(&mut file, out).map(|_| ())
            }
        })?;
        written.push(path);
    }
    Ok(written)
}

fn numbered(dest: &Path, n: usize) -> PathBuf {
    let stem = dest.file_stem().unwrap_or_default().to_string_lossy();
    let ext = dest.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    dest.with_file_name(format!("{stem}-{n}{ext}"))
}

/// Never leaves half a file under the final name.
fn write_whole(dest: &Path, write: impl FnOnce(&mut Counter<BufWriter<File>>) -> std::io::Result<()>) -> Result<()> {
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(".part");
    let tmp = dest.with_file_name(name);
    let run = || {
        let mut out = Counter { inner: BufWriter::with_capacity(256 << 10, File::create(&tmp)?), at: 0 };
        write(&mut out)?;
        out.inner.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        std::fs::rename(&tmp, dest)
    };
    run().map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        disk(dest, e)
    })
}

struct Counter<W> {
    inner: W,
    at: u64,
}

impl<W: Write> Write for Counter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.at += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

fn invalid(what: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, what.to_string())
}

struct Jpeg {
    width: u32,
    height: u32,
    components: u8,
    orientation: u8,
    size: u64,
}

fn inspect(path: &Path) -> std::io::Result<Jpeg> {
    let mut head = Vec::new();
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    file.take(64 << 10).read_to_end(&mut head)?;
    let (width, height, components) = crate::scan::jpeg_frame(&head).ok_or_else(|| invalid("not a JPEG"))?;
    Ok(Jpeg { width, height, components, orientation: orientation(&head), size })
}

/// The engine turns pages by writing a minimal big-endian Exif block right after the start marker.
fn orientation(head: &[u8]) -> u8 {
    let tag = b"\xFF\xE1\x00\x22Exif\0\0MM\0\x2A\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0";
    match head.get(2..2 + tag.len()) {
        Some(t) if t == tag => head.get(2 + tag.len()).copied().unwrap_or(1),
        _ => 1,
    }
}

/// The JPEG data is embedded as it is; a turned page is turned by the drawing matrix.
fn pdf<W: Write>(pages: &[ScannedPage], out: &mut Counter<W>) -> std::io::Result<()> {
    let mut offsets = Vec::new();
    out.write_all(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n")?;
    let mut object = |out: &mut Counter<W>, n: usize| {
        offsets.push((n, out.at));
        writeln!(out, "{n} 0 obj")
    };
    object(out, 1)?;
    out.write_all(b"<</Type/Catalog/Pages 2 0 R>>\nendobj\n")?;
    object(out, 2)?;
    let kids: String = (0..pages.len()).map(|i| format!("{} 0 R ", 3 + i * 3)).collect();
    write!(out, "<</Type/Pages/Count {}/Kids[{}]>>\nendobj\n", pages.len(), kids.trim_end())?;
    for (i, page) in pages.iter().enumerate() {
        let n = 3 + i * 3;
        let jpeg = inspect(&page.path)?;
        let points = |px: u32| f64::from(px) * 72.0 / f64::from(page.dpi.max(1));
        let (iw, ih) = (points(jpeg.width), points(jpeg.height));
        // Image space is a unit square with the origin at the bottom left.
        let (w, h, matrix) = match jpeg.orientation {
            6 => (ih, iw, format!("0 {:.3} {ih:.3} 0 0 {iw:.3}", -iw)),
            3 => (iw, ih, format!("{:.3} 0 0 {:.3} {iw:.3} {ih:.3}", -iw, -ih)),
            8 => (ih, iw, format!("0 {iw:.3} {:.3} 0 {ih:.3} 0", -ih)),
            _ => (iw, ih, format!("{iw:.3} 0 0 {ih:.3} 0 0")),
        };
        let content = format!("q {matrix} cm /P Do Q");
        object(out, n)?;
        write!(
            out,
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 {w:.3} {h:.3}]/Contents {} 0 R/Resources<</XObject<</P {} 0 R>>>>>>\nendobj\n",
            n + 1,
            n + 2
        )?;
        object(out, n + 1)?;
        write!(out, "<</Length {}>>stream\n{content}\nendstream\nendobj\n", content.len())?;
        object(out, n + 2)?;
        writeln!(
            out,
            "<</Type/XObject/Subtype/Image/Width {}/Height {}/BitsPerComponent 8/ColorSpace/{}/Filter/DCTDecode/Length {}>>stream",
            jpeg.width,
            jpeg.height,
            if jpeg.components == 1 { "DeviceGray" } else { "DeviceRGB" },
            jpeg.size
        )?;
        let copied = std::io::copy(&mut File::open(&page.path)?.take(jpeg.size), out)?;
        if copied != jpeg.size {
            return Err(invalid("page changed while it was being saved"));
        }
        out.write_all(b"\nendstream\nendobj\n")?;
    }
    let xref = out.at;
    write!(out, "xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1)?;
    offsets.sort_unstable();
    for (_, at) in &offsets {
        writeln!(out, "{at:010} 00000 n ")?;
    }
    write!(out, "trailer\n<</Size {}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n", offsets.len() + 1)
}

fn png<W: Write>(page: &ScannedPage, out: &mut Counter<W>) -> std::io::Result<()> {
    if page.dpi > crate::scan::PLAIN_DPI {
        return Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "too large for PNG, use PDF or JPG"));
    }
    let jpeg = inspect(&page.path)?;
    let mut decoder = jpeg_decoder::Decoder::new(BufReader::new(File::open(&page.path)?));
    let pixels = decoder.decode().map_err(|e| invalid(&e.to_string()))?;
    let (w, h, c) = (jpeg.width as usize, jpeg.height as usize, usize::from(jpeg.components));
    if pixels.len() < w * h * c {
        return Err(invalid("image is cut short"));
    }
    let turned = matches!(jpeg.orientation, 6 | 8);
    let (width, height) = if turned { (h, w) } else { (w, h) };
    let mut encoder = ::png::Encoder::new(out, width as u32, height as u32);
    encoder.set_color(if c == 1 { ::png::ColorType::Grayscale } else { ::png::ColorType::Rgb });
    encoder.set_compression(::png::Compression::Fast);
    let dots = u32::from(page.dpi) * 10_000 / 254;
    encoder.set_pixel_dims(Some(::png::PixelDimensions { xppu: dots, yppu: dots, unit: ::png::Unit::Meter }));
    let mut writer = encoder.write_header()?;
    let mut stream = writer.stream_writer()?;
    // One row at a time: no second copy of the image.
    let mut row = Vec::with_capacity(width * c);
    for y in 0..height {
        row.clear();
        for x in 0..width {
            let (sx, sy) = match jpeg.orientation {
                6 => (y, h - 1 - x),
                3 => (w - 1 - x, h - 1 - y),
                8 => (w - 1 - y, x),
                _ => (x, y),
            };
            let at = (sy * w + sx) * c;
            row.extend_from_slice(&pixels[at..at + c]);
        }
        stream.write_all(&row)?;
    }
    stream.finish()?;
    Ok(())
}
