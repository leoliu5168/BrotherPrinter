//! Scan one page and report time and peak memory.
//! usage: scan_once <ip> <dpi> <color|gray|text> <out dir> [sim]   ("sim" = printer-sim's ports)
use bp_net::Ports;
use bp_types::*;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let ports =
        if args.get(5).is_some() { Ports { snmp: 16161, raw: 19100, scan: 15492, http: 18080 } } else { Ports::default() };
    let color = match args[3].as_str() {
        "gray" => ScanColor::Gray,
        "text" => ScanColor::BlackWhite,
        _ => ScanColor::Color,
    };
    let request = ScanRequest {
        dpi: args[2].parse().unwrap(),
        color,
        paper: PaperSize::A4,
        brightness: 50,
        contrast: 50,
        route: ScanRoute::Direct,
    };
    let (ctx, _progress) = JobCtx::new();
    let started = std::time::Instant::now();
    match bp_net::scan(args[1].parse().unwrap(), ports, &request, args[4].as_ref(), &ctx).await {
        Err(e) => println!("{e}"),
        Ok(pages) => {
            let pdf = std::path::Path::new(&args[4]).join(format!("{}-{}.pdf", args[2], args[3]));
            bp_net::export_pages(&pages, ExportFormat::Pdf, &pdf).await.unwrap();
            let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
            let peak = status.lines().find(|l| l.starts_with("VmHWM")).unwrap_or_default().to_string();
            println!("{} dpi {}: {:?}, {} KB, {peak}", args[2], args[3], started.elapsed(), pdf.metadata().unwrap().len() / 1024);
        }
    }
}
