//! System fonts for PDFs that do not embed theirs, which is common for Chinese documents.
use hayro::hayro_interpret::font::{FallbackFontQuery, FontQuery};
use hayro::hayro_interpret::hayro_cmap::CidFamily;
use hayro::hayro_interpret::FontResolverFn;
use std::sync::{Arc, OnceLock};

/// Same type as hayro_font::FontData, which hayro does not re-export.
type FontData = Arc<dyn AsRef<[u8]> + Send + Sync>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Script {
    Traditional,
    Simplified,
    Japanese,
    Korean,
}

/// Path, face index. The first one that exists wins.
type Candidates = &'static [(&'static str, u32)];

fn sans(script: Script) -> Candidates {
    match script {
        Script::Traditional => &[
            ("C:/Windows/Fonts/msjh.ttc", 0),
            ("/system/fonts/NotoSansCJK-Regular.ttc", 3),
            ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 3),
        ],
        Script::Simplified => &[
            ("C:/Windows/Fonts/msyh.ttc", 0),
            ("/system/fonts/NotoSansCJK-Regular.ttc", 2),
            ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 2),
        ],
        Script::Japanese => &[
            ("C:/Windows/Fonts/YuGothM.ttc", 0),
            ("C:/Windows/Fonts/msgothic.ttc", 0),
            ("/system/fonts/NotoSansCJK-Regular.ttc", 0),
            ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 0),
        ],
        Script::Korean => &[
            ("C:/Windows/Fonts/malgun.ttf", 0),
            ("/system/fonts/NotoSansCJK-Regular.ttc", 1),
            ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 1),
        ],
    }
}

fn serif(script: Script) -> Candidates {
    match script {
        Script::Traditional => &[
            ("C:/Windows/Fonts/mingliu.ttc", 1),
            ("/system/fonts/NotoSerifCJK-Regular.ttc", 3),
            ("/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc", 3),
        ],
        Script::Simplified => &[
            ("C:/Windows/Fonts/simsun.ttc", 0),
            ("/system/fonts/NotoSerifCJK-Regular.ttc", 2),
            ("/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc", 2),
        ],
        _ => &[],
    }
}

const KAI: Candidates = &[("C:/Windows/Fonts/kaiu.ttf", 0)];

pub fn resolver() -> FontResolverFn {
    Arc::new(|query| match query {
        FontQuery::Standard(font) => Some(font.get_font_data()),
        FontQuery::Fallback(query) => cjk(query).or_else(|| Some(query.pick_standard_font().get_font_data())),
    })
}

fn cjk(query: &FallbackFontQuery) -> Option<(FontData, u32)> {
    let name = [&query.post_script_name, &query.font_name, &query.font_family]
        .into_iter()
        .flatten()
        .map(|n| n.to_lowercase())
        .collect::<Vec<_>>()
        .join(" ");
    let script = match query.character_collection.as_ref().map(|c| &c.family) {
        Some(CidFamily::AdobeCNS1) => Script::Traditional,
        Some(CidFamily::AdobeGB1) => Script::Simplified,
        Some(CidFamily::AdobeJapan1) => Script::Japanese,
        Some(CidFamily::AdobeKorea1) => Script::Korean,
        _ => by_name(&name)?,
    };
    let kai = name.contains("kai") || name.contains("dfkai") || name.contains("標楷");
    let ming = query.is_serif || ["ming", "sung", "song", "sun", "serif", "明體"].iter().any(|s| name.contains(s));
    let mut lists: Vec<Candidates> = Vec::new();
    if kai {
        lists.push(KAI);
    }
    if kai || ming {
        lists.push(serif(script));
    }
    lists.push(sans(script));
    lists.into_iter().flatten().find_map(|(path, index)| Some((load(path)?, *index)))
}

fn by_name(name: &str) -> Option<Script> {
    let has = |list: &[&str]| list.iter().any(|s| name.contains(s));
    if has(&["mingliu", "jhenghei", "dfkai", "biaukai", "msung", "mhei", "明體", "黑體", "標楷"]) {
        Some(Script::Traditional)
    } else if has(&["simsun", "simhei", "yahei", "kaiti", "fangsong", "stsong", "stheiti"]) {
        Some(Script::Simplified)
    } else if has(&["gothic-", "mincho", "meiryo", "heiseimin", "kozmin"]) {
        Some(Script::Japanese)
    } else if has(&["batang", "gulim", "dotum", "malgun"]) {
        Some(Script::Korean)
    } else {
        None
    }
}

/// CJK collections are 20-120 MB: map them, so only the glyphs in use occupy memory.
fn load(path: &'static str) -> Option<FontData> {
    static OPEN: OnceLock<std::sync::Mutex<Vec<(&'static str, Option<FontData>)>>> = OnceLock::new();
    let mut open = OPEN.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, font)) = open.iter().find(|(p, _)| *p == path) {
        return font.clone();
    }
    let font = std::fs::File::open(path).ok().and_then(|file| {
        // SAFETY: system font files are not modified in place while the app runs; the OS replaces
        // them by writing a new file.
        let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
        Some(Arc::new(map) as FontData)
    });
    open.push((path, font.clone()));
    font
}
