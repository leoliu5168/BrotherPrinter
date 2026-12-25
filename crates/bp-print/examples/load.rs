//! How long opening a document and showing a page takes, and how much memory.
//! usage: load <file>...
fn memory(what: &str) -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = status.lines().find(|l| l.starts_with(what)).unwrap_or_default();
    line.split_whitespace().nth(1).and_then(|v| v.parse().ok()).unwrap_or(0) / 1024
}

#[tokio::main]
async fn main() {
    for path in std::env::args().skip(1) {
        let path = std::path::PathBuf::from(path);
        let start = std::time::Instant::now();
        let info = bp_print::document_info(&path, None).await.unwrap();
        let open = start.elapsed();
        let start = std::time::Instant::now();
        bp_print::render_preview(&path, None, info.pages, 1400).await.unwrap();
        let (preview, peak, anonymous) = (start.elapsed(), memory("VmHWM"), memory("RssAnon"));
        println!("{} pages: open {open:.0?}, last page {preview:.0?}, peak {peak} MB, now {anonymous} MB", info.pages);
    }
}
