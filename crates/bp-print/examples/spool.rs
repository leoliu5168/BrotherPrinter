//! Print a file into another file through a local socket, and report time and peak memory.
//! usage: spool <in> <out> [normal|fine|draft] [preview.png]
use bp_types::*;
use tokio::io::AsyncReadExt;

fn peak() -> String {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    status.lines().find(|l| l.starts_with("VmHWM")).unwrap_or("VmHWM: ?").split_whitespace().collect::<Vec<_>>().join(" ")
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let quality = match args.get(3).map(String::as_str) {
        Some("fine") => PrintQuality::Fine,
        Some("draft") => PrintQuality::Draft,
        _ => PrintQuality::Normal,
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = listener.local_addr().unwrap();
    let out = args[2].clone();
    let sink = tokio::spawn(async move {
        let (mut s, _) = listener.accept().await.unwrap();
        let mut file = tokio::fs::File::create(out).await.unwrap();
        let mut first = [0u8; 2048];
        let started = std::time::Instant::now();
        let n = s.read(&mut first).await.unwrap();
        tokio::io::AsyncWriteExt::write_all(&mut file, &first[..n]).await.unwrap();
        let bytes = tokio::io::copy(&mut s, &mut file).await.unwrap() + n as u64;
        (bytes, started.elapsed())
    });
    let (ctx, _progress) = JobCtx::new();
    let options =
        PrintOptions { paper: PaperSize::A4, quality, copies: 1, fit: FitMode::Fit, pages: vec![], turned: false, darkness: 0 };
    let request = PrintRequest { path: args[1].clone().into(), title: "spool".into(), options };
    let started = std::time::Instant::now();
    let result = bp_print::print_document(target, &request, None, &ctx).await;
    let took = started.elapsed();
    if let Err(e) = result {
        println!("{e}");
        return;
    }
    let (bytes, _) = sink.await.unwrap();
    println!("{:?} {} KB {}", took, bytes / 1024, peak());
    if let Some(png) = args.get(4) {
        std::fs::write(png, bp_print::render_preview(&request.path, None, 1, 1200).await.unwrap()).unwrap();
    }
}
