//! Which files the page may name, and what exported files are called.
use bp_types::*;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

/// Without the ending.
pub const REPORT: &str = "SwiftPrint 診斷報告";

/// The page can only have a file read that the user chose, or that we made ourselves. Even a
/// page that has been taken over by a hostile document cannot reach anything else.
pub struct Allowed {
    cache: PathBuf,
    chosen: Mutex<HashSet<PathBuf>>,
}

impl Allowed {
    pub fn new(cache: &Path) -> Self {
        let _ = std::fs::create_dir_all(cache);
        // Resolved once, so that it compares with resolved paths below.
        let cache = cache.canonicalize().unwrap_or_else(|_| cache.to_path_buf());
        Self { cache, chosen: Mutex::default() }
    }

    pub fn add(&self, paths: &[PathBuf]) {
        crate::lock(&self.chosen).extend(paths.iter().cloned());
    }

    pub fn check(&self, path: &Path) -> Result<()> {
        // Chosen files come back letter for letter as they were handed out.
        let chosen = crate::lock(&self.chosen).contains(path);
        // Resolving first defeats "cache/../../secret" and links that lead out of the cache.
        if chosen || path.canonicalize().is_ok_and(|p| p.starts_with(&self.cache)) {
            return Ok(());
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        Err(AppError::new(ErrorCode::FileAccess, format!("{name}: not a file the user opened")))
    }
}

/// Folders cannot be printed, and a name that is not valid Unicode cannot travel to the page.
pub fn only_files(mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
    paths.retain(|p| p.to_str().is_some() && p.is_file());
    paths
}

/// File arguments as absolute paths. Anything that starts with a dash is not for us.
#[cfg_attr(mobile, allow(dead_code))]
pub fn from_arguments(args: impl IntoIterator<Item = impl AsRef<Path>>, cwd: &Path) -> Vec<PathBuf> {
    let is_option = |p: &Path| p.to_string_lossy().starts_with('-');
    args.into_iter().filter(|a| !is_option(a.as_ref())).map(|a| cwd.join(a)).collect()
}

pub fn extension(format: ExportFormat) -> &'static str {
    match format {
        ExportFormat::Pdf | ExportFormat::PdfSmall => "pdf",
        ExportFormat::Jpg => "jpg",
        ExportFormat::Png => "png",
    }
}

/// Makes a name typed by the user fit for every file system we meet.
pub fn safe_name(name: &str) -> String {
    let clean: String =
        name.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c }).take(120).collect();
    let clean = clean.trim_matches([' ', '.']);
    if clean.is_empty() {
        return "掃描".into();
    }
    // Windows keeps these for devices, with any extension.
    let base = clean.split('.').next().unwrap_or_default().trim().to_ascii_uppercase();
    let numbered = |p: &str| base.strip_prefix(p).is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit());
    if ["CON", "PRN", "AUX", "NUL"].contains(&base.as_str()) || numbered("COM") || numbered("LPT") {
        return format!("_{clean}");
    }
    clean.into()
}

/// Several pictures are saved as name-1.jpg, name-2.jpg... next to the name that was confirmed.
/// Picks another base when one of those exists, for nobody was asked about replacing it.
#[cfg_attr(mobile, allow(dead_code))]
pub fn free_for_numbering(dest: &Path, count: usize) -> PathBuf {
    let stem = dest.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let ext = dest.extension().unwrap_or_default().to_string_lossy().into_owned();
    let taken = |stem: &str| (1..=count).any(|i| dest.with_file_name(format!("{stem}-{i}.{ext}")).exists());
    let mut stems = std::iter::once(stem.clone()).chain((2..1000).map(|n| format!("{stem} ({n})")));
    let free = stems.find(|s| !taken(s)).unwrap_or(stem);
    dest.with_file_name(format!("{free}.{ext}"))
}

/// As in the plugin's Incoming.kt.
const INCOMING: &str = "incoming";

/// The phone's file chooser and share sheet hand out streams, so the plugin keeps a copy of each file
/// in a folder of its own here. Once the user has put the document away it only takes up space.
/// Files that lie elsewhere belong to the user and stay.
pub fn drop_copy(cache: &Path, path: &Path) {
    let (Ok(cache), Ok(path)) = (cache.canonicalize(), path.canonicalize()) else { return };
    let ours = path.strip_prefix(cache.join(INCOMING)).ok().and_then(|p| p.components().next());
    if let Some(folder) = ours {
        let _ = std::fs::remove_dir_all(cache.join(INCOMING).join(folder));
    }
}

/// Exports on their way to another program or to the phone's Downloads.
fn exports(cache: &Path) -> PathBuf {
    cache.join("exports")
}

/// Kept until the next start: a program that was given a file may read it much later.
pub fn empty_exports(cache: &Path) {
    let _ = std::fs::remove_dir_all(exports(cache));
}

pub fn new_export_folder(cache: &Path) -> Result<PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let dir = exports(cache).join(NEXT.fetch_add(1, Ordering::Relaxed).to_string());
    std::fs::create_dir_all(&dir).map_err(|e| AppError::new(ErrorCode::FileAccess, format!("exports: {e}")))?;
    Ok(dir)
}

/// Everything in the folder in page order: name-2 before name-10.
pub fn in_order(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    files.sort_by_key(|p| (p.as_os_str().len(), p.clone()));
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("swiftprint-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn only_our_own_copies_are_dropped() {
        let dir = folder("drop");
        let cache = dir.join("cache");
        for name in ["cache/incoming/a-1/big.pdf", "cache/incoming/a-2/other.pdf", "cache/scans/page.jpg", "home/big.pdf"] {
            let path = dir.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"x").unwrap();
        }
        drop_copy(&cache, &cache.join("incoming/a-1/big.pdf"));
        for kept in ["home/big.pdf", "cache/scans/page.jpg", "cache/incoming", "cache/incoming/a-1/../../../home/big.pdf"] {
            drop_copy(&cache, &dir.join(kept));
        }
        assert!(!cache.join("incoming/a-1").exists());
        for kept in ["cache/incoming/a-2/other.pdf", "cache/scans/page.jpg", "home/big.pdf"] {
            assert!(dir.join(kept).exists(), "{kept}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_chosen_files_and_the_cache_are_readable() {
        let dir = folder("allowed");
        let cache = dir.join("cache");
        let allowed = Allowed::new(&cache);
        for name in ["chosen.pdf", "secret.txt", "cache/page.jpg"] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        allowed.add(&[dir.join("chosen.pdf")]);

        assert!(allowed.check(&dir.join("chosen.pdf")).is_ok());
        assert!(allowed.check(&cache.join("page.jpg")).is_ok());
        for refused in [dir.join("secret.txt"), cache.join("../secret.txt"), cache.join("missing.pdf"), PathBuf::from("")] {
            assert_eq!(allowed.check(&refused).unwrap_err().code, ErrorCode::FileAccess, "{}", refused.display());
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.join("secret.txt"), cache.join("link")).unwrap();
            assert!(allowed.check(&cache.join("link")).is_err());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refusal_does_not_reveal_the_folder() {
        let allowed = Allowed::new(&folder("reveal"));
        assert!(!allowed.check(Path::new("/home/someone/private.pdf")).unwrap_err().detail.contains("someone"));
    }

    #[test]
    fn names_are_made_safe() {
        for (typed, saved) in [
            ("掃描 2026-12-25", "掃描 2026-12-25"),
            ("../../etc/passwd", "_.._etc_passwd"),
            (r"C:\a", "C__a"),
            (" . ", "掃描"),
            ("", "掃描"),
            ("con", "_con"),
            ("COM1.x", "_COM1.x"),
            ("common", "common"),
            ("a\nb", "a_b"),
        ] {
            assert_eq!(safe_name(typed), saved, "{typed:?}");
        }
        assert_eq!(safe_name(&"長".repeat(500)).chars().count(), 120);
    }

    #[test]
    fn arguments_become_absolute_paths() {
        let cwd = std::env::temp_dir();
        assert_eq!(from_arguments(["--flag", "a.pdf", "-x"], &cwd), [cwd.join("a.pdf")]);
        let absolute = cwd.join("b.pdf");
        assert_eq!(from_arguments([absolute.clone()], Path::new("elsewhere")), [absolute]);
    }

    #[test]
    fn folders_and_missing_files_are_left_out() {
        let dir = folder("only-files");
        let file = dir.join("a.pdf");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(only_files(vec![dir.clone(), file.clone(), dir.join("missing")]), [file]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn numbered_pictures_never_replace_others() {
        let dir = folder("numbering");
        let dest = dir.join("scan.jpg");
        assert_eq!(free_for_numbering(&dest, 3), dest);
        std::fs::write(dir.join("scan-3.jpg"), b"x").unwrap();
        assert_eq!(free_for_numbering(&dest, 2), dest);
        assert_eq!(free_for_numbering(&dest, 3), dir.join("scan (2).jpg"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn page_order_is_numeric() {
        let dir = folder("order");
        for n in [10, 2, 1] {
            std::fs::write(dir.join(format!("a-{n}.png")), b"x").unwrap();
        }
        assert_eq!(in_order(&dir), [dir.join("a-1.png"), dir.join("a-2.png"), dir.join("a-10.png")]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
