//! Brother's downloads: which files are worth opening, and how to get the driver out of them.
//!
//! Brother publishes self-extracting .exe files. Which archiver made them differs between packages
//! and could not be checked for the DCP-1610W, so nothing is assumed: the file is searched for a
//! ZIP, CAB or 7-Zip archive, and that archive is unpacked by us. No code from the package runs for
//! that. What cannot be unpacked this way is left to the user and Brother's own installer.
use super::inf::{decode, Inf, Windows};
use super::model::Model;
use std::io::{self, Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::{Component, Path, PathBuf};

const MIN_SIZE: u64 = 2 << 20;
const MAX_SIZE: u64 = 1 << 30;
/// Limits for unpacking and searching; the real packages stay far below.
const MAX_UNPACKED: u64 = 2 << 30;
const MAX_ENTRIES: usize = 20_000;
const MAX_INF: u64 = 4 << 20;

// ----------------------------------------------------------------- names -----

/// Could this download hold the driver? Names seen from Brother: `Y14D_C1_UW-inst-F1.EXE`,
/// `HL-1210W-inst-A1-us.EXE`, `Brother_DCP_1610W_Printer_Win10_x64.EXE`. Unfinished downloads end in
/// .crdownload, .part or .tmp and never match.
pub fn looks_like_package(file_name: &str, size: u64, model: &Model) -> bool {
    let name = file_name.to_ascii_lowercase();
    let Some((stem, "exe" | "zip")) = name.rsplit_once('.') else { return false };
    if !(MIN_SIZE..=MAX_SIZE).contains(&size) {
        return false;
    }
    let plain: String = stem.chars().filter(char::is_ascii_alphanumeric).collect();
    if ["uninst", "firmware", "fwup", "iprint", "manual", "linux", "macos"].iter().any(|w| plain.contains(w)) {
        return false;
    }
    let number: String = model.as_str().to_ascii_lowercase().chars().filter(char::is_ascii_alphanumeric).collect();
    let series = number.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    // `y14d_c1_...`: the year the driver family was made.
    let family = matches!(stem.as_bytes(), [b'y', a, b, c, b'_', ..] if a.is_ascii_digit() && b.is_ascii_digit() && c.is_ascii_lowercase());
    plain.contains(series)
        || family
        || (plain.contains("brother") && ["driver", "inst", "print"].iter().any(|w| plain.contains(w)))
}

/// A path inside an archive as a harmless relative path, or None.
pub fn safe_relative(name: &str) -> Option<PathBuf> {
    let parts: Vec<&str> = name.split(['/', '\\']).collect();
    let ok = |p: &&str| {
        !p.is_empty()
            && !p.ends_with(['.', ' '])
            && !p.chars().any(|c| c.is_control() || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|'))
    };
    parts.iter().all(ok).then(|| parts.iter().collect())
}

// ------------------------------------------------------- inside an exe file ---

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Cab,
    SevenZip,
}

/// The bytes a self-extractor carries behind its program: after the last section, before the
/// digital signature. None when the file is not a Windows program.
pub fn payload(file: &mut (impl Read + Seek)) -> io::Result<Option<Range<u64>>> {
    let len = file.seek(SeekFrom::End(0))?;
    let mut at = |offset: u64, size: usize| -> io::Result<Vec<u8>> {
        let mut bytes = vec![0; size];
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(&mut bytes)?;
        Ok(bytes)
    };
    let le16 = |b: &[u8], i: usize| u64::from(u16::from_le_bytes([b[i], b[i + 1]]));
    let le32 = |b: &[u8], i: usize| u64::from(u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]));
    if len < 0x200 {
        return Ok(None);
    }
    let dos = at(0, 0x40)?;
    let pe = le32(&dos, 0x3c);
    if &dos[..2] != b"MZ" || pe + 0x200 > len {
        return Ok(None);
    }
    let head = at(pe, 24)?;
    if &head[..4] != b"PE\0\0" {
        return Ok(None);
    }
    let (sections, optional) = (le16(&head, 6), le16(&head, 20));
    let table = pe + 24 + optional;
    if sections == 0 || sections > 96 || table + sections * 40 > len {
        return Ok(None);
    }
    let mut start = 0;
    for row in at(table, sections as usize * 40)?.chunks_exact(40) {
        let (size, offset) = (le32(row, 16), le32(row, 20));
        if size > 0 {
            start = start.max(offset + size);
        }
    }
    // Data directory 4 is the signature; its place depends on 32 or 64 bit.
    let options = at(pe + 24, optional as usize)?;
    let directory = if options.starts_with(&[0x0b, 0x02]) { 112 } else { 96 } + 4 * 8;
    let signature = if options.len() >= directory + 8 { le32(&options, directory) } else { 0 };
    let end = if signature > start { signature.min(len) } else { len };
    Ok((start < end).then_some(start..end))
}

/// First CAB or 7-Zip archive anywhere in the file (some extractors keep it in a resource).
pub fn find_archive(file: &mut (impl Read + Seek)) -> io::Result<Option<(Kind, Range<u64>)>> {
    const HEAD: usize = 36;
    let len = file.seek(SeekFrom::End(0))?;
    file.seek(SeekFrom::Start(0))?;
    let mut buffer = vec![0u8; 1 << 20];
    let (mut base, mut have) = (0u64, 0usize);
    loop {
        let read = file.read(&mut buffer[have..])?;
        have += read;
        let last = read == 0;
        let scan = if last { have } else { have.saturating_sub(HEAD - 1) };
        for i in 0..scan {
            if matches!(buffer[i], b'M' | b'7') {
                let head = &buffer[i..(i + HEAD).min(have)];
                if let Some((kind, size)) = archive_head(head, len - (base + i as u64)) {
                    let start = base + i as u64;
                    return Ok(Some((kind, start..start + size)));
                }
            }
        }
        if last {
            return Ok(None);
        }
        buffer.copy_within(scan..have, 0);
        base += scan as u64;
        have -= scan;
    }
}

fn archive_head(head: &[u8], room: u64) -> Option<(Kind, u64)> {
    let le32 = |i: usize| u64::from(u32::from_le_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]));
    let le64 = |i: usize| le32(i) | le32(i + 4) << 32;
    if head.len() < 32 {
        return None;
    }
    if head.starts_with(b"MSCF\0\0\0\0") {
        let (size, files) = (le32(8), le32(16));
        // Version 1.3 is the only one there is.
        let sane = le32(12) == 0 && (36..size).contains(&files) && head[24..26] == [3, 1] && size <= room;
        return sane.then_some((Kind::Cab, size));
    }
    if head.starts_with(b"7z\xbc\xaf\x27\x1c\0") {
        let size = 32u64.checked_add(le64(12))?.checked_add(le64(20))?;
        return (size > 32 && size <= room).then_some((Kind::SevenZip, size));
    }
    None
}

/// A part of a file that looks like a whole one.
pub struct Slice<R> {
    inner: R,
    range: Range<u64>,
    at: u64,
}

impl<R: Read + Seek> Slice<R> {
    pub fn new(inner: R, range: Range<u64>) -> Self {
        Self { inner, range, at: 0 }
    }
}

impl<R: Read + Seek> Read for Slice<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = (self.range.end - self.range.start).saturating_sub(self.at);
        let want = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        self.inner.seek(SeekFrom::Start(self.range.start + self.at))?;
        let read = self.inner.read(&mut buf[..want])?;
        self.at += read as u64;
        Ok(read)
    }
}

impl<R: Read + Seek> Seek for Slice<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let len = self.range.end - self.range.start;
        let target = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(n) => len.checked_add_signed(n),
            SeekFrom::Current(n) => self.at.checked_add_signed(n),
        };
        self.at = target.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        Ok(self.at)
    }
}

// --------------------------------------------------------------- archives -----

/// An archive that can be unpacked in part. `want` sees the entry's name as stored.
pub trait Archive {
    fn unpack(&mut self, want: &dyn Fn(&str) -> bool, dest: &Path) -> io::Result<()>;
}

pub struct Zip<R>(zip::ZipArchive<R>);

impl<R: Read + Seek> Zip<R> {
    pub fn open(reader: R) -> Option<Self> {
        zip::ZipArchive::new(reader).ok().filter(|z| !z.is_empty()).map(Zip)
    }
}

impl<R: Read + Seek> Archive for Zip<R> {
    fn unpack(&mut self, want: &dyn Fn(&str) -> bool, dest: &Path) -> io::Result<()> {
        let mut room = MAX_UNPACKED;
        for i in 0..self.0.len().min(MAX_ENTRIES) {
            let entry = self.0.by_index(i).map_err(io::Error::other)?;
            let Some(name) = entry.name().ok().map(std::borrow::Cow::into_owned) else { continue };
            if entry.is_dir() || !want(&name) {
                continue;
            }
            let Some(path) = safe_relative(&name) else { continue };
            let path = dest.join(path);
            std::fs::create_dir_all(path.parent().unwrap_or(dest))?;
            let mut out = std::fs::File::create(&path)?;
            let written = io::copy(&mut entry.take(room + 1), &mut out)?;
            room = room.checked_sub(written).ok_or_else(|| io::Error::other("the archive unpacks to more than 2 GB"))?;
        }
        Ok(())
    }
}

// ----------------------------------------------------------------- search ----

/// Does a text file contain this ASCII word, in a one or two byte encoding? A quick look before
/// reading hundreds of INFs properly.
pub fn mentions(bytes: &[u8], word: &str) -> bool {
    let wide: Vec<u8> = word.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let contains = |needle: &[u8]| {
        let first = needle[0];
        let mut rest = bytes;
        while let Some(at) = rest.iter().position(|b| *b == first) {
            if rest[at..].starts_with(needle) {
                return true;
            }
            rest = &rest[at + 1..];
        }
        false
    };
    contains(word.as_bytes()) || contains(&wide)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Printer,
    Scanner,
}

#[derive(Debug, Clone, Copy)]
pub struct Wanted<'a> {
    pub part: Part,
    pub model: &'a Model,
    pub windows: Windows,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub inf: PathBuf,
    /// The signed list of the package's files, if it lies next to the INF.
    pub catalog: Option<PathBuf>,
    /// The driver's name; for a scanner that of the device.
    pub driver: String,
    /// See `Model::rank`; always 0 for a scanner, which is chosen by its hardware id.
    pub rank: u8,
}

/// Reads one INF. `complete`: its signed catalog must lie next to it.
pub fn read_inf(path: &Path, wanted: Wanted, complete: bool) -> Option<Found> {
    if std::fs::metadata(path).ok()?.len() > MAX_INF {
        return None;
    }
    let inf = Inf::parse(&decode(&std::fs::read(path).ok()?));
    let (rank, driver) = match wanted.part {
        Part::Printer if inf.is_printer() => {
            let names = inf.models(wanted.windows);
            wanted.model.best(&names).map(|(rank, name)| (rank, name.clone()))?
        }
        Part::Scanner if inf.is_scanner() => {
            let id = wanted.model.network_scanner_id()?;
            let is_ours = |ids: &Vec<String>| ids.iter().any(|i| i.eq_ignore_ascii_case(id));
            (0, inf.devices(wanted.windows).into_iter().find(|(_, ids)| is_ours(ids))?.0)
        }
        _ => return None,
    };
    let catalog = inf.catalog(wanted.windows.arch).and_then(|name| Some(path.parent()?.join(safe_relative(&name)?)));
    let catalog = catalog.filter(|c| c.is_file());
    if complete && catalog.is_none() {
        return None;
    }
    Some(Found { inf: path.to_path_buf(), catalog, driver, rank })
}

/// The best driver INF in a folder. Does not follow links; `depth` 0 means only `dir` itself.
pub fn search(dir: &Path, depth: usize, wanted: Wanted, complete: bool) -> Option<Found> {
    let mut queue = std::collections::VecDeque::from([(dir.to_path_buf(), 0)]);
    let mut seen = 0;
    let mut best: Option<Found> = None;
    while let Some((dir, level)) = queue.pop_front() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            seen += 1;
            if seen > MAX_ENTRIES {
                return best;
            }
            let path = entry.path();
            match entry.file_type() {
                Ok(t) if t.is_dir() && level < depth => queue.push_back((path, level + 1)),
                Ok(t) if t.is_file() && has_extension(&path, "inf") => {
                    let found = read_inf(&path, wanted, complete);
                    if let Some(found) = found.filter(|f| best.as_ref().is_none_or(|b| f.rank < b.rank)) {
                        best = Some(found);
                    }
                }
                _ => {}
            }
        }
    }
    best
}

pub fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case(extension))
}

/// Unpacks the INFs first and then only the folder of the one that fits: a full Brother package is
/// 150 MB and more, the driver a fraction of it.
pub fn unpack_driver(archive: &mut dyn Archive, dest: &Path, wanted: Wanted) -> io::Result<Option<Found>> {
    let infs = dest.join("inf");
    archive.unpack(&|name| name.to_ascii_lowercase().ends_with(".inf"), &infs)?;
    let Some(found) = search(&infs, 12, wanted, false) else { return Ok(None) };
    let folder = found.inf.parent().and_then(|p| p.strip_prefix(&infs).ok()).unwrap_or(Path::new(""));
    let folder: Vec<String> = parts(folder);
    let inside = |name: &str| {
        safe_relative(name).is_some_and(|p| {
            let p = parts(&p);
            p.len() > folder.len() && p.iter().zip(&folder).all(|(a, b)| a.eq_ignore_ascii_case(b))
        })
    };
    let all = dest.join("driver");
    archive.unpack(&inside, &all)?;
    Ok(search(&all, 12, wanted, true))
}

fn parts(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(|c| match c {
            Component::Normal(p) => Some(p.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
pub mod tests {
    use super::super::inf::tests::{SAMPLE, SCANNER};
    use super::super::inf::Arch;
    use super::*;
    use std::io::{Cursor, Write};

    fn model() -> Model {
        Model::of_printer("DCP-1610W")
    }
    fn wanted(model: &Model) -> Wanted<'_> {
        Wanted { part: Part::Printer, model, windows: Windows { arch: Arch::X64, build: 19045, server: false } }
    }
    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bp-package-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
    fn zip_with(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, body) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(body).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }
    /// The smallest thing with a PE layout: one section, then `data`, then a "signature".
    pub fn exe_with(data: &[u8], signature: &[u8]) -> Vec<u8> {
        let mut exe = vec![0u8; 0x400];
        exe[..2].copy_from_slice(b"MZ");
        exe[0x3c] = 0x80;
        exe[0x80..0x84].copy_from_slice(b"PE\0\0");
        exe[0x86] = 1; // sections
        exe[0x94] = 0xf0; // size of the optional header
        exe[0x98..0x9a].copy_from_slice(&[0x0b, 0x02]);
        let section = 0x98 + 0xf0;
        exe[section + 16..section + 20].copy_from_slice(&0x200u32.to_le_bytes());
        exe[section + 20..section + 24].copy_from_slice(&0x200u32.to_le_bytes());
        if !signature.is_empty() {
            let at = 0x400 + data.len() as u32;
            exe[0x98 + 144..0x98 + 148].copy_from_slice(&at.to_le_bytes());
        }
        [&exe, data, signature].concat()
    }

    #[test]
    fn recognises_brother_downloads() {
        let m = model();
        let big = 40 << 20;
        for good in [
            "DCP-1610W-inst-A1-as.EXE",
            "Y14D_C1_UW-inst-F1.EXE",
            "Y14A_C1-hostm-1610.exe",
            "Brother_DCP_1610W_Printer_Win10_x64 (1).EXE",
            "brother-driver.zip",
        ] {
            assert!(looks_like_package(good, big, &m), "{good}");
        }
        for bad in [
            "DCP-1610W-inst-A1-as.EXE.crdownload",
            "DCP-1610W-inst.EXE.part",
            "dcp1610w.tmp",
            "DCP-1610W.pdf",
            "brother iprint&scan setup.exe",
            "dcp1610w_firmware.exe",
            "chrome_installer.exe",
            "yellow_print.exe",
            "noextension",
            "",
        ] {
            assert!(!looks_like_package(bad, big, &m), "{bad}");
        }
        assert!(!looks_like_package("DCP-1610W-inst.EXE", 4096, &m));
    }

    #[test]
    fn archive_paths_stay_inside() {
        assert_eq!(safe_relative("a/b\\c.inf"), Some(["a", "b", "c.inf"].iter().collect()));
        for bad in ["../x", "a/../x", "/x", "\\x", "C:\\x", "a//x", "a/./x", "x.", "x:y", "", "a\0"] {
            assert_eq!(safe_relative(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn unpacks_only_the_driver_from_a_signed_self_extractor() {
        let dir = temp("sfx");
        let zip = zip_with(&[
            ("install/Setup.exe", b"never touched"),
            ("install/driver/32_64/BRPRM14A.INF", SAMPLE.as_bytes()),
            ("install/driver/32_64/brprm14a.cat", b"catalog"),
            ("install/driver/32_64/amd64/brprm14a.dl_", b"dll"),
            ("install/driver/other/other.inf", b"[Version]\nClass=Printer\n"),
            ("../evil.inf", SAMPLE.as_bytes()),
        ]);
        let exe = exe_with(&zip, &[7; 4096]);
        let mut file = Cursor::new(exe);
        let range = payload(&mut file).unwrap().unwrap();
        assert_eq!(range, 0x400..0x400 + zip.len() as u64);
        let mut archive = Zip::open(Slice::new(file, range)).unwrap();
        let m = model();
        let result = unpack_driver(&mut archive, &dir, wanted(&m));
        // Linux is case sensitive about BRPRM14A.CAT; Windows is not.
        if cfg!(windows) {
            assert_eq!(result.unwrap().unwrap().driver, "Brother DCP-1610W series");
        } else {
            assert_eq!(result.unwrap(), None);
            let folder = dir.join("driver/install/driver/32_64");
            std::fs::rename(folder.join("brprm14a.cat"), folder.join("BRPRM14A.CAT")).unwrap();
            let found = search(&dir.join("driver"), 12, wanted(&m), true).unwrap();
            assert_eq!((found.driver.as_str(), found.rank), ("Brother DCP-1610W series", 0));
        }
        assert!(dir.join("driver/install/driver/32_64/amd64/brprm14a.dl_").is_file());
        assert!(!dir.join("driver/install/Setup.exe").exists() && !dir.parent().unwrap().join("evil.inf").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_models_own_driver_wins_over_the_class_driver() {
        // Shaped like the class driver's INF: many ids, few names.
        const CLASS: &str = "[Version]\nClass=Printer\nCatalogFile=CLASS.CAT\nClassVer=4.0\n\
            [Manufacturer]\n%Brother%=MFC_PRN,NTamd64\n\
            [MFC_PRN.NTamd64]\n\
            \"Brother Laser Type1 Class Driver\"\t= BRIBMF01,{1814D4B4-DC78-42e9-8CB0-C77D7DE8FC65}\n\
            \"Brother Laser Type1 Class Driver\"\t= BRIBMF01,1284_CID_BROTHER_LASER_TYPE1\n\
            \"Brother Laser Leg Type1 Class Driver\"\t= BRIBMF02,BROTHERHL-5340D_SERI4CBA\n\
            [Strings]\nBrother=\"Brother\"\n";
        let dir = temp("class");
        let m = model();
        for (name, body) in [("a.inf", CLASS), ("CLASS.CAT", "x"), ("BRPRM14A.CAT", "x")] {
            std::fs::write(dir.join(name), body).unwrap();
        }
        let class = search(&dir, 0, wanted(&m), true).unwrap();
        assert_eq!((class.driver.as_str(), class.rank), ("Brother Laser Type1 Class Driver", super::super::model::CLASS_DRIVER));
        std::fs::write(dir.join("b.inf"), SAMPLE).unwrap();
        assert_eq!(search(&dir, 0, wanted(&m), true).unwrap().driver, "Brother DCP-1610W series");
        let other = Model::parse("HL-L2300D").unwrap();
        assert_eq!(search(&dir, 0, wanted(&other), true), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn printer_and_scanner_are_told_apart_in_one_folder() {
        let dir = temp("both");
        let m = model();
        for (name, body) in [("p.inf", SAMPLE), ("s.inf", SCANNER), ("BRPRM14A.CAT", "x"), ("brimm14a.cat", "x")] {
            std::fs::write(dir.join(name), body).unwrap();
        }
        let scanner = Wanted { part: Part::Scanner, ..wanted(&m) };
        assert_eq!(search(&dir, 0, wanted(&m), true).unwrap().driver, "Brother DCP-1610W series");
        let found = search(&dir, 0, scanner, true).unwrap();
        assert_eq!((found.driver.as_str(), found.inf), ("Brother DCP-1610W LAN", dir.join("s.inf")));
        let sister = Model::parse("DCP-1610NW").unwrap();
        assert_eq!(search(&dir, 0, Wanted { model: &sister, ..scanner }, true).unwrap().driver, "Brother DCP-1610NW LAN");
        let other = Model::parse("DCP-1602").unwrap();
        assert_eq!(search(&dir, 0, Wanted { model: &other, ..scanner }, true), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_quick_look_finds_the_maker_in_both_encodings() {
        let wide: Vec<u8> = SAMPLE.encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert!(mentions(SAMPLE.as_bytes(), "Brother") && mentions(&wide, "Brother"));
        assert!(!mentions(b"BBrothe Brothe", "Brother") && !mentions(b"", "Brother"));
    }

    #[test]
    fn finds_cab_and_7z_in_an_exe() {
        let mut cab = b"MSCF\0\0\0\0".to_vec();
        cab.extend(100u32.to_le_bytes());
        cab.extend([0; 4]);
        cab.extend(44u32.to_le_bytes());
        cab.extend([0; 4]);
        cab.extend([3, 1]);
        cab.resize(100, 0);
        let mut seven = b"7z\xbc\xaf\x27\x1c\0\x04".to_vec();
        seven.extend([0; 4]);
        seven.extend(40u64.to_le_bytes());
        seven.extend(8u64.to_le_bytes());
        seven.resize(80, 0);
        let find = |data: &[u8]| find_archive(&mut Cursor::new(exe_with(data, &[]))).unwrap();
        // A signature split over two reads is still found.
        let far = [vec![b'M'; (1 << 20) - 0x400 - 3], cab.clone()].concat();
        assert_eq!(find(&far), Some((Kind::Cab, (1 << 20) - 3..(1 << 20) + 97)));
        assert_eq!(find(&seven), Some((Kind::SevenZip, 0x400..0x450)));
        assert_eq!(find(&seven[..60]), None);
        assert_eq!(find(b"MSCF is only text here, nothing that could be opened"), None);
        assert_eq!(payload(&mut Cursor::new(b"PK\x03\x04".repeat(200))).unwrap(), None);
        assert_eq!(payload(&mut Cursor::new(exe_with(b"", &[]))).unwrap(), None);
    }

    #[test]
    fn a_package_without_catalog_is_not_a_package() {
        let dir = temp("cat");
        let m = model();
        std::fs::write(dir.join("a.INF"), SAMPLE).unwrap();
        let here = wanted(&m);
        assert!(search(&dir, 0, here, false).is_some());
        assert_eq!(search(&dir, 0, wanted(&m), true), None);
        std::fs::write(dir.join("BRPRM14A.CAT"), "x").unwrap();
        assert!(search(&dir, 0, wanted(&m), true).is_some());
        assert_eq!(search(&dir, 0, Wanted { windows: Windows { arch: Arch::Arm64, ..here.windows }, ..here }, true), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
