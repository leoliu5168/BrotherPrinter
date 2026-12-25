//! Just enough INF reading to answer "does this file install our printer, and under which name".
//!
//! Driver names are always taken from the INF, never from a list in this program: Brother may call
//! the entry "Brother DCP-1610W series" in one package and something else in the next.
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arch {
    X86,
    X64,
    Arm64,
}

impl Arch {
    /// As written in `[Manufacturer]` decorations.
    fn decoration(self) -> &'static str {
        match self {
            Arch::X86 => "ntx86",
            Arch::X64 => "ntamd64",
            Arch::Arm64 => "ntarm64",
        }
    }
}

/// The Windows a driver is wanted for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Windows {
    pub arch: Arch,
    pub build: u32,
    pub server: bool,
}

/// INFs come as UTF-16 (usually with a byte order mark) or in some ANSI code page. Everything we
/// look at is ASCII, so an unknown code page only needs to survive, not to be right.
pub fn decode(bytes: &[u8]) -> String {
    let utf16 = |bytes: &[u8], unit: fn([u8; 2]) -> u16| {
        String::from_utf16_lossy(&bytes.chunks_exact(2).map(|b| unit([b[0], b[1]])).collect::<Vec<_>>())
    };
    match bytes {
        [0xff, 0xfe, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [0xef, 0xbb, 0xbf, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        // No mark: an INF starts with ASCII, so a zero in the first pair tells the width and order.
        [a, 0, ..] if *a != 0 => utf16(bytes, u16::from_le_bytes),
        [0, b, ..] if *b != 0 => utf16(bytes, u16::from_be_bytes),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// `key = value, value`; a line without `=` has an empty key.
struct Entry {
    key: String,
    values: Vec<String>,
}

pub struct Inf {
    /// Section names are lower case; repeated sections are joined, as Windows does.
    sections: HashMap<String, Vec<Entry>>,
}

impl Inf {
    pub fn parse(text: &str) -> Self {
        let mut sections: HashMap<String, Vec<Entry>> = HashMap::new();
        let mut current = String::new();
        let mut lines = text.lines();
        while let Some(line) = lines.next() {
            let mut line = without_comment(line).trim().to_string();
            while line.ends_with('\\') {
                line.pop();
                let Some(next) = lines.next() else { break };
                line.push_str(without_comment(next).trim());
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.split(']').next()) {
                current = name.trim().to_ascii_lowercase();
                sections.entry(current.clone()).or_default();
            } else if !line.is_empty() {
                sections.entry(current.clone()).or_default().push(entry(&line));
            }
        }
        Inf { sections }
    }

    fn section(&self, name: &str) -> &[Entry] {
        self.sections.get(&name.to_ascii_lowercase()).map_or(&[], Vec::as_slice)
    }

    fn value(&self, section: &str, key: &str) -> Option<String> {
        let entry = self.section(section).iter().find(|e| e.key.eq_ignore_ascii_case(key))?;
        entry.values.first().map(|v| self.expand(v))
    }

    /// Replaces `%token%` from `[Strings]`. An unknown token stays as it is.
    fn expand(&self, text: &str) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some(start) = rest.find('%') {
            out.push_str(&rest[..start]);
            let after = &rest[start + 1..];
            let Some(end) = after.find('%') else {
                out.push_str(&rest[start..]);
                return out;
            };
            let token = &after[..end];
            let known = self.section("strings").iter().find(|e| e.key.eq_ignore_ascii_case(token));
            match known.and_then(|e| e.values.first()) {
                Some(value) => out.push_str(value),
                None if token.is_empty() => out.push('%'),
                None => out.push_str(&rest[start..start + end + 2]),
            }
            rest = &after[end + 1..];
        }
        out + rest
    }

    fn is_class(&self, name: &str, id: &str) -> bool {
        let named = self.value("version", "class").is_some_and(|c| c.eq_ignore_ascii_case(name));
        named || self.value("version", "classguid").is_some_and(|g| g.eq_ignore_ascii_case(id))
    }

    pub fn is_printer(&self) -> bool {
        self.is_class("printer", "{4d36e979-e325-11ce-bfc1-08002be10318}")
    }

    /// Scanners and cameras.
    pub fn is_scanner(&self) -> bool {
        self.is_class("image", "{6bdd1fc6-810f-11d0-bec7-08002be2092f}")
    }

    /// The signed catalog that belongs to this INF. Without one Windows refuses the package.
    pub fn catalog(&self, arch: Arch) -> Option<String> {
        let decorated = format!("catalogfile.{}", arch.decoration());
        [&decorated, "catalogfile.nt", "catalogfile"].iter().find_map(|key| self.value("version", key))
    }

    /// Every device this INF installs on the given Windows, as its name and its hardware ids. Only
    /// the most specific section counts, also when it is empty: that is how an INF says no.
    pub fn devices(&self, windows: Windows) -> Vec<(String, Vec<String>)> {
        let mut devices = Vec::new();
        for maker in self.section("manufacturer") {
            // `%Brother% = Brother, NTx86, NTamd64.6.0`; a lone `Brother` is its own section name.
            let Some((base, targets)) = maker.values.split_first() else { continue };
            let base = self.expand(base);
            let best = targets.iter().filter_map(|t| target_version(t, windows).map(|v| (v, t))).max();
            let section = match best {
                Some((_, target)) => format!("{base}.{target}"),
                // Only 32-bit Windows accepts an undecorated section.
                None if windows.arch == Arch::X86 => base,
                None => continue,
            };
            // `"Name" = install section, id, id`
            let entries = self.section(&section).iter().filter(|e| !e.key.is_empty());
            devices.extend(entries.map(|e| (self.expand(&e.key), e.values.iter().skip(1).map(|id| self.expand(id)).collect())));
        }
        devices
    }

    /// The names of `devices`, each once.
    pub fn models(&self, windows: Windows) -> Vec<String> {
        let mut names = Vec::new();
        for (name, _) in self.devices(windows) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names
    }
}

/// `NTamd64[.major[.minor[.product[.suite[.build]]]]]` -> how well it fits, or None when it is for
/// another processor, another edition or a newer Windows than 10.0.`build`.
fn target_version(target: &str, windows: Windows) -> Option<(u32, u32, u32, bool)> {
    let mut parts = target.trim().split('.');
    if !parts.next()?.eq_ignore_ascii_case(windows.arch.decoration()) {
        return None;
    }
    let numbers: Vec<u32> = parts.map(|p| p.trim().parse().unwrap_or(0)).collect();
    let at = |i: usize| numbers.get(i).copied().unwrap_or(0);
    // 1 is a workstation, 2 a domain controller, 3 a server, 0 everything.
    let product = at(2);
    let edition = product == 0 || (product == 1) != windows.server;
    let version = (at(0), at(1), at(4));
    (edition && version <= (10, 0, windows.build)).then_some((version.0, version.1, version.2, product != 0))
}

/// Cuts at the first `;` outside quotes.
fn without_comment(line: &str) -> &str {
    let mut quoted = false;
    for (i, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted => return &line[..i],
            _ => {}
        }
    }
    line
}

fn entry(line: &str) -> Entry {
    let (mut key, mut values, mut field) = (None, Vec::new(), String::new());
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            // A doubled quote inside quotes is a quote.
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                field.push('"');
            }
            '"' => quoted = !quoted,
            '=' if !quoted && key.is_none() && values.is_empty() => key = Some(std::mem::take(&mut field).trim().to_string()),
            ',' if !quoted => values.push(std::mem::take(&mut field).trim().to_string()),
            _ => field.push(c),
        }
    }
    values.push(field.trim().to_string());
    Entry { key: key.unwrap_or_default(), values }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Shaped like Brother's own packages (one INF for the family, several Windows versions).
    pub const SAMPLE: &str = r#"
; Brother mono laser
[Version]
Signature="$Windows NT$"
Class=Printer
ClassGUID={4D36E979-E325-11CE-BFC1-08002BE10318}
Provider=%Brother%
CatalogFile=BRPRM14A.CAT   ; signed
DriverVer=04/10/2014,1.0.0.0

[Manufacturer]
%Brother% = Brother, NTx86, NTamd64, \
            NTamd64.6.3, NTamd64.99.0

[Brother]
"Brother OLD" = OLD.DSI

[Brother.NTx86]
"Brother DCP-1610W series 32" = BRDCP1610W.DSI,USBPRINT\BrotherDCP-1610W_serF875

[Brother.NTamd64]
"Brother DCP-1610W series" = BRDCP1610W.DSI,USBPRINT\BrotherDCP-1610W_serF875

[Brother.NTamd64.6.3]
%M1610% = BRDCP1610W.DSI,USBPRINT\BrotherDCP-1610W_serF875,BrotherDCP-1610W_serF875
"Brother MFC-1910W ""Pro"" series" = BRMFC1910W.DSI

[Brother.NTamd64.99.0]
"Brother from the future" = X

[Strings]
Brother = "Brother"
M1610 = "Brother DCP-1610W series" ; 100%
"#;

    fn on(arch: Arch, build: u32) -> Windows {
        Windows { arch, build, server: false }
    }

    /// Shaped like Brother's scanner INF, which leaves servers out with an empty section.
    pub const SCANNER: &str = r#"
[Version]
Class=Image
CatalogFile=brimm14a.cat
[Manufacturer]
%Manufact%=MODEL,NTx86.6.0.1,NTamd64.5.2.1,NTamd64.6.0.1,NTamd64.5.2
[MODEL.NTamd64.5.2.1]
"XP" = XP, VID_04F9&PID_035B&NETSCN
[MODEL.NTamd64.6.0.1]
%USB%  = DC1610W.USB.SCN, USB\VID_04F9&PID_035B&MI_01
%LAN%  = DC1610W.NET.SCN, VID_04F9&PID_035B&NETSCN
"Brother DCP-1610NW LAN" = DC1610NW.NET.SCN,VID_04F9&PID_035C&NETSCN
[MODEL.NTamd64.5.2] ; XP and later (Server & DomainControler)
[Strings]
Manufact = "Brother"
USB = "Brother DCP-1610W"
LAN = "Brother DCP-1610W LAN"
"#;

    #[test]
    fn a_scanner_inf_is_for_workstations() {
        let inf = Inf::parse(SCANNER);
        assert!(inf.is_scanner() && !inf.is_printer());
        let here = on(Arch::X64, 22631);
        let lan = ("Brother DCP-1610W LAN".to_string(), vec!["VID_04F9&PID_035B&NETSCN".to_string()]);
        assert_eq!((inf.devices(here).len(), inf.devices(here)[1].clone()), (3, lan));
        assert!(inf.devices(Windows { server: true, ..here }).is_empty());
        // Named for an edition beats the same version for all.
        let both = "[Manufacturer]\nB=B,NTamd64.6.0,NTamd64.6.0.3\n[B.NTamd64.6.0]\nAll=x\n[B.NTamd64.6.0.3]\nServer=x\n";
        assert_eq!(Inf::parse(both).models(Windows { server: true, ..here }), ["Server"]);
        assert_eq!(Inf::parse(both).models(here), ["All"]);
    }

    #[test]
    fn reads_models_for_the_right_processor_and_windows() {
        let inf = Inf::parse(SAMPLE);
        assert!(inf.is_printer());
        assert_eq!(inf.catalog(Arch::X64).as_deref(), Some("BRPRM14A.CAT"));
        let x64 = inf.models(on(Arch::X64, 19045));
        assert_eq!(x64, ["Brother DCP-1610W series", "Brother MFC-1910W \"Pro\" series"]);
        assert_eq!(inf.models(on(Arch::X86, 19045)), ["Brother DCP-1610W series 32"]);
        assert!(inf.models(on(Arch::Arm64, 26100)).is_empty());
    }

    #[test]
    fn reads_every_encoding() {
        let le: Vec<u8> = SAMPLE.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let be: Vec<u8> = SAMPLE.encode_utf16().flat_map(u16::to_be_bytes).collect();
        let marked = |mark: &[u8], body: &[u8]| [mark, body].concat();
        let mut ansi = SAMPLE.as_bytes().to_vec();
        ansi.extend_from_slice(b"\r\nCopyright = \"\xa9 \xa5\xfe\"");
        for bytes in
            [marked(&[0xff, 0xfe], &le), marked(&[0xfe, 0xff], &be), le, be, marked(b"\xef\xbb\xbf", SAMPLE.as_bytes()), ansi]
        {
            // `\n` first in SAMPLE is what the heuristics for unmarked UTF-16 look at.
            assert_eq!(Inf::parse(&decode(&bytes)).models(on(Arch::X64, 19045)).len(), 2);
        }
    }

    #[test]
    fn build_numbers_and_missing_sections() {
        let text = "[Manufacturer]\nBrother=B,NTamd64.10.0...22000,NTamd64.10.0\n[B.NTamd64.10.0]\nOld=x\n[B.NTamd64.10.0...22000]\nNew=x\n";
        assert_eq!(Inf::parse(text).models(on(Arch::X64, 19045)), ["Old"]);
        assert_eq!(Inf::parse(text).models(on(Arch::X64, 22631)), ["New"]);
        assert!(Inf::parse("").models(on(Arch::X64, 1)).is_empty());
        assert!(Inf::parse("[Manufacturer]\nx=\n=y,NTamd64\n[").models(on(Arch::X64, 1)).is_empty());
        assert!(!Inf::parse("[Version]\nClass=Image\n").is_printer());
    }
}
