//! Convert files and report time and peak memory: convert <out dir> <file>...
fn main() {
    if let Some(code) = bp_office::run_if_asked(std::env::args_os().skip(1)) {
        std::process::exit(code);
    }
    run();
}

#[tokio::main]
async fn run() {
    if std::env::var_os("CHILD").is_some() {
        bp_office::use_program(std::env::current_exe().unwrap());
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    for file in &args[1..] {
        let src = std::path::Path::new(file);
        let out = std::path::Path::new(&args[0]).join(src.file_name().unwrap()).with_extension("pdf");
        let started = std::time::Instant::now();
        let result = match bp_office::detect(src) {
            Ok(kind) => bp_office::convert_to_pdf(src, kind, &out, bp_types::CancellationToken::new()).await.map(|()| kind),
            Err(e) => Err(e),
        };
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        let line = |k: &str| {
            status.lines().find(|l| l.starts_with(k)).unwrap_or_default().split_whitespace().nth(1).unwrap_or("?").to_string()
        };
        println!("{file}: {result:?} {:?} peak {} KB, now {} KB", started.elapsed(), line("VmHWM"), line("VmRSS"));
    }
}
