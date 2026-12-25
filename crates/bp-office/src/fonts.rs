//! Traditional Chinese fonts. Documents name them in Chinese or English, or not at all; without
//! help the layout engine falls back to Simplified Chinese glyph shapes.
use crate::corrupt;
use bp_types::*;
use std::io::{Cursor, Read, Write};
use std::path::Path;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy)]
pub struct Families {
    pub sans: &'static str,
    pub serif: &'static str,
    pub kai: &'static str,
    /// Monospaced variant of `serif`.
    pub ming: &'static str,
}

/// What this device really has.
pub fn installed() -> Option<Families> {
    static FOUND: OnceLock<Option<Families>> = OnceLock::new();
    *FOUND.get_or_init(|| {
        let first = |list: &[(&str, &'static str)]| list.iter().find(|(path, _)| Path::new(path).exists()).map(|(_, f)| *f);
        let sans = first(&[
            ("C:/Windows/Fonts/msjh.ttc", "Microsoft JhengHei"),
            ("/system/fonts/NotoSansCJK-Regular.ttc", "Noto Sans CJK TC"),
            ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", "Noto Sans CJK TC"),
        ])?;
        let noto = first(&[
            ("/system/fonts/NotoSerifCJK-Regular.ttc", "Noto Serif CJK TC"),
            ("/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc", "Noto Serif CJK TC"),
        ]);
        let serif = first(&[("C:/Windows/Fonts/mingliu.ttc", "PMingLiU")]).or(noto).unwrap_or(sans);
        let ming = first(&[("C:/Windows/Fonts/mingliu.ttc", "MingLiU")]).or(noto).unwrap_or(sans);
        let kai = first(&[("C:/Windows/Fonts/kaiu.ttf", "DFKai-SB")]).unwrap_or(serif);
        Some(Families { sans, serif, kai, ming })
    })
}

fn substitutions(f: &Families, word: bool) -> Vec<(String, String)> {
    let named: [(&[&str], &str); 4] = [
        (&["新細明體", "PMingLiU", "新細明體-ExtB", "PMingLiU-ExtB"], f.serif),
        (&["細明體", "MingLiU", "細明體-ExtB", "MingLiU-ExtB", "細明體_HKSCS", "MingLiU_HKSCS"], f.ming),
        (&["微軟正黑體", "Microsoft JhengHei", "微軟正黑體 Light", "Microsoft JhengHei Light", "Microsoft JhengHei UI"], f.sans),
        (&["標楷體", "DFKai-SB", "BiauKai"], f.kai),
    ];
    let mut out: Vec<_> = named
        .iter()
        .flat_map(|(names, family)| names.iter().map(move |n| (format!("=\"{n}\""), format!("=\"{family}\""))))
        .filter(|(from, to)| from != to)
        .collect();
    // An empty East Asian theme font means "whatever the system uses".
    let default = if word { f.serif } else { f.sans };
    out.push(("<a:ea typeface=\"\"".into(), format!("<a:ea typeface=\"{default}\"")));
    out
}

/// Rewrites font names inside the document; everything else is copied as it is.
pub fn localize(data: Vec<u8>, families: &Families) -> Result<Vec<u8>> {
    let mut zip = zip::ZipArchive::new(Cursor::new(&data)).map_err(corrupt)?;
    let word = zip.index_for_name("word/document.xml").is_some();
    let rules = substitutions(families, word);
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::with_capacity(data.len())));
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(corrupt)?;
        let name = entry.name().map_err(corrupt)?.into_owned();
        if !name.ends_with(".xml") || entry.size() > 64 << 20 {
            drop(entry);
            out.raw_copy_file(zip.by_index_raw(i).map_err(corrupt)?).map_err(corrupt)?;
            continue;
        }
        let mut xml = String::new();
        if entry.read_to_string(&mut xml).is_err() {
            // Not UTF-8: leave it to the converter.
            drop(entry);
            out.raw_copy_file(zip.by_index_raw(i).map_err(corrupt)?).map_err(corrupt)?;
            continue;
        }
        if name.starts_with("xl/worksheets/") && xml.contains(" hidden=") {
            xml = crate::sheets::without_hidden(&xml);
        }
        for (from, to) in &rules {
            if xml.contains(from.as_str()) {
                xml = xml.replace(from.as_str(), to);
            }
        }
        out.start_file(name, zip::write::SimpleFileOptions::default()).map_err(corrupt)?;
        out.write_all(xml.as_bytes()).map_err(corrupt)?;
    }
    Ok(out.finish().map_err(corrupt)?.into_inner())
}
