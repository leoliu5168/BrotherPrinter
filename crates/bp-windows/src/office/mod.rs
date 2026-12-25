//! PDF export through an installed Microsoft Office: exactly the layout the user knows.
//!
//! Office is driven through late-bound COM. The rules, because it is the user's own Office:
//! documents the user has open are never touched, Word and Excel always get a new hidden instance,
//! a PowerPoint that is already running (it only ever runs once) keeps running, and nothing may
//! ask a question on a screen nobody looks at.
#![cfg_attr(not(windows), allow(dead_code))]
use bp_types::*;
use std::path::{Path, PathBuf};

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod dispatch;
#[cfg(windows)]
mod export;
#[cfg(all(windows, test))]
mod fake;
#[cfg(windows)]
mod process;
mod watch;

/// Whether Microsoft Office can export this kind of document. Fast: registry only.
pub fn office_available(kind: DocumentKind) -> bool {
    #[cfg(windows)]
    return export::available(kind);
    #[cfg(not(windows))]
    {
        let _ = kind;
        false
    }
}

/// Export through the installed Office. Never touches documents the user has open.
///
/// Returns within 300 ms of a cancellation; closing Office goes on in the background.
pub async fn office_to_pdf(src: &Path, kind: DocumentKind, out_pdf: &Path, cancel: CancellationToken) -> Result<()> {
    #[cfg(windows)]
    return export::run(src, kind, out_pdf, cancel).await;
    #[cfg(not(windows))]
    {
        let _ = (src, kind, out_pdf, cancel);
        Err(AppError::new(ErrorCode::NotSupportedHere, "Windows only"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Program {
    Word,
    PowerPoint,
    Excel,
}

impl Program {
    fn for_kind(kind: DocumentKind) -> Option<Self> {
        match kind {
            DocumentKind::Word => Some(Self::Word),
            DocumentKind::PowerPoint => Some(Self::PowerPoint),
            DocumentKind::Excel => Some(Self::Excel),
            // Word would open plain text too, but guesses the encoding worse than bp-office.
            DocumentKind::Pdf | DocumentKind::Image | DocumentKind::Text => None,
        }
    }

    fn prog_id(self) -> &'static str {
        match self {
            Self::Word => "Word.Application",
            Self::PowerPoint => "PowerPoint.Application",
            Self::Excel => "Excel.Application",
        }
    }

    /// Lower case. Other office suites register the same ProgIDs for their own programs.
    fn exe(self) -> &'static str {
        match self {
            Self::Word => "winword.exe",
            Self::PowerPoint => "powerpnt.exe",
            Self::Excel => "excel.exe",
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Word => "docx",
            Self::PowerPoint => "pptx",
            Self::Excel => "xlsx",
        }
    }
}

/// The program in a `LocalServer32` command line such as `"C:\...\WINWORD.EXE" /Automation`.
fn program_path(command: &str) -> PathBuf {
    let command = command.trim();
    if let Some(quoted) = command.strip_prefix('"') {
        return quoted.split('"').next().unwrap_or_default().into();
    }
    // Unquoted paths contain spaces, so the end of the name is the only landmark.
    let end = command.to_ascii_lowercase().find(".exe").map_or(command.len(), |i| i + 4);
    command[..end].into()
}

/// Office does not accept the `\\?\` form of a path.
fn plain_path(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.starts_with(r"UNC\") => format!(r"\\{}", &rest[4..]).into(),
        Some(rest) => rest.to_string().into(),
        None => path.to_path_buf(),
    }
}

/// Name of our copy. It keeps the user's file name, which headers and footers may print, but stays
/// short because Excel refuses paths over 218 characters.
fn copy_name(source: &Path, program: Program) -> String {
    let stem = source.file_stem().unwrap_or_default().to_string_lossy();
    // Brackets mark a workbook inside an Excel reference.
    let stem: String = stem.chars().take(80).map(|c| if c == '[' || c == ']' { '_' } else { c }).collect();
    let extension = source.extension().map_or(program.extension().into(), |e| e.to_string_lossy());
    format!("{}.{extension}", if stem.trim().is_empty() { "document" } else { stem.trim_end() })
}

/// Whether opening needs a password, for all formats since 97. Asked before Office gets to see the
/// file, because PowerPoint has no way to say "do not ask for one".
fn is_encrypted(data: &[u8]) -> bool {
    if !data.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
        return false;
    }
    // Since 2007: the real file is a stream of this name (directory entries are 128 bytes).
    let name: Vec<u8> = "EncryptedPackage".encode_utf16().flat_map(u16::to_le_bytes).collect();
    if data.chunks_exact(128).any(|entry| entry.starts_with(&name)) {
        return true;
    }
    // ppt: CurrentUserAtom of size 20 whose token says "encrypted".
    if data.windows(8).any(|w| w == [0x14, 0, 0, 0, 0xDF, 0xC4, 0xD1, 0xF3]) {
        return true;
    }
    // Streams start on a sector boundary.
    data.chunks_exact(512).any(|sector| match sector {
        // doc: fEncrypted in the file information block.
        [0xEC, 0xA5, ..] => sector[0x0B] & 1 != 0,
        // xls: a FilePass record soon after the first BOF.
        [0x09, 0x08, 0x10, 0x00, ..] => {
            let mut at = 20;
            (0..8).any(|_| {
                let Some(&[a, b, c, d]) = sector.get(at..at + 4) else { return false };
                at += 4 + usize::from(u16::from_le_bytes([c, d]));
                [a, b] == [0x2F, 0x00]
            })
        }
        _ => false,
    })
}

#[derive(Debug, Clone, PartialEq)]
struct Process {
    id: u32,
    parent: u32,
    /// Lower-case file name.
    exe: String,
}

/// The `exe` that COM started for us between two looks at the process list: new, and a child of a
/// service host. One that the user starts has Explorer or another program as its parent. When in
/// doubt there is no answer, because the answer may get terminated.
fn started_by_com(before: &[Process], now: &[Process], exe: &str) -> Option<u32> {
    let mut new = now.iter().filter(|p| {
        p.exe == exe
            && !before.iter().any(|b| b.id == p.id)
            && now.iter().any(|parent| parent.id == p.parent && parent.exe == "svchost.exe")
    });
    let found = new.next()?;
    new.next().is_none().then_some(found.id)
}

/// COM wants the named arguments first, then the positional ones from last to first.
fn argument_order<T>(positional: Vec<T>, named: Vec<T>) -> Vec<T> {
    named.into_iter().chain(positional.into_iter().rev()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_program_in_a_command_line() {
        for (command, path) in [
            (r#""C:\Program Files\Office16\WINWORD.EXE" /Automation"#, r"C:\Program Files\Office16\WINWORD.EXE"),
            (r"C:\Program Files\Office16\EXCEL.EXE /automation", r"C:\Program Files\Office16\EXCEL.EXE"),
            (r"C:\PROGRA~1\POWERPNT.exe", r"C:\PROGRA~1\POWERPNT.exe"),
            ("", ""),
        ] {
            assert_eq!(program_path(command), PathBuf::from(path));
        }
    }

    #[test]
    fn keeps_the_file_name_but_not_what_office_rejects() {
        assert_eq!(copy_name(Path::new("a/季報 [v2].xlsx"), Program::Excel), "季報 _v2_.xlsx");
        assert_eq!(copy_name(Path::new("a/letter"), Program::Word), "letter.docx");
        let long = format!("{}.pptx", "長".repeat(200));
        assert_eq!(copy_name(Path::new(&long), Program::PowerPoint).chars().count(), 85);
        assert_eq!(plain_path(Path::new(r"\\?\C:\cache\1")), PathBuf::from(r"C:\cache\1"));
        assert_eq!(plain_path(Path::new(r"\\?\UNC\nas\cache")), PathBuf::from(r"\\nas\cache"));
        assert_eq!(plain_path(Path::new(r"C:\cache")), PathBuf::from(r"C:\cache"));
    }

    fn ole(sectors: &[&[u8]]) -> Vec<u8> {
        let mut data = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
        for (i, sector) in sectors.iter().enumerate() {
            data.resize(512 * (i + 1), 0);
            data.extend_from_slice(sector);
        }
        data.resize(512 * (sectors.len() + 1), 0);
        data
    }

    #[test]
    fn recognises_encrypted_documents_of_every_format() {
        let package: Vec<u8> = "EncryptedPackage".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert!(is_encrypted(&ole(&[&package])));

        let doc = |flags: u8| [0xEC, 0xA5, 0xC1, 0, 0, 0, 0, 0, 0, 0, 0, flags, 0, 0];
        assert!(is_encrypted(&ole(&[&[], &doc(0x13)])));
        assert!(!is_encrypted(&ole(&[&[], &doc(0x12)])));

        let bof = [&[0x09, 0x08, 0x10, 0x00][..], &[0; 16]].concat();
        let interface = [0xE1, 0x00, 0x02, 0x00, 0xB0, 0x04];
        assert!(is_encrypted(&ole(&[&[&bof[..], &[0x2F, 0x00, 0x36, 0x00]].concat()])));
        assert!(is_encrypted(&ole(&[&[&bof[..], &[0x86, 0, 0, 0], &[0x2F, 0x00, 0x36, 0x00]].concat()])));
        assert!(!is_encrypted(&ole(&[&[&bof[..], &interface].concat()])));

        let user = |token: [u8; 4]| [&[0, 0, 0xF6, 0x0F, 0x20, 0, 0, 0, 0x14, 0, 0, 0][..], &token].concat();
        assert!(is_encrypted(&ole(&[&user([0xDF, 0xC4, 0xD1, 0xF3])])));
        assert!(!is_encrypted(&ole(&[&user([0x5F, 0xC0, 0x91, 0xE3])])));

        assert!(!is_encrypted(b"PK\x03\x04"));
        assert!(!is_encrypted(b""));
    }

    #[test]
    fn only_an_unmistakable_process_is_ours() {
        let p = |id, parent, exe: &str| Process { id, parent, exe: exe.into() };
        let before = vec![p(4, 0, "svchost.exe"), p(8, 0, "explorer.exe"), p(20, 8, "winword.exe"), p(21, 4, "winword.exe")];
        let with = |more: &[Process]| [&before[..], more].concat();
        let find = |now: &[Process]| started_by_com(&before, now, "winword.exe");

        assert_eq!(find(&with(&[p(30, 4, "winword.exe")])), Some(30));
        // The user started another one at the same moment.
        assert_eq!(find(&with(&[p(30, 4, "winword.exe"), p(31, 8, "winword.exe")])), Some(30));
        assert_eq!(find(&with(&[p(31, 8, "winword.exe")])), None);
        // Some other program automates Word too: no telling which is ours.
        assert_eq!(find(&with(&[p(30, 4, "winword.exe"), p(32, 4, "winword.exe")])), None);
        assert_eq!(find(&with(&[p(30, 4, "excel.exe")])), None);
        assert_eq!(find(&before), None);
    }

    #[test]
    fn arguments_go_named_first_then_reversed() {
        assert_eq!(argument_order(vec![1, 2, 3], vec![10, 20]), [10, 20, 3, 2, 1]);
        assert_eq!(argument_order(Vec::<i32>::new(), vec![]), []);
    }

    #[test]
    fn only_office_documents_go_to_office() {
        assert_eq!(Program::for_kind(DocumentKind::Excel), Some(Program::Excel));
        for kind in [DocumentKind::Pdf, DocumentKind::Image, DocumentKind::Text] {
            assert_eq!(Program::for_kind(kind), None);
            assert!(!office_available(kind));
        }
    }
}
