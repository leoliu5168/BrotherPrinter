//! Scanning through Brother's WIA driver, for when the direct protocol is not usable.
#![cfg_attr(not(windows), allow(dead_code))]
use bp_types::*;
use std::net::IpAddr;
use std::path::Path;

mod bitmap;
#[cfg(windows)]
mod transfer;
#[cfg(windows)]
pub use transfer::names as scanner_names;

/// `DriverMissing` when there is no Brother scanner in Windows.
pub async fn wia_scan(ip: IpAddr, req: &ScanRequest, out_dir: &Path, ctx: &JobCtx) -> Result<Vec<ScannedPage>> {
    #[cfg(windows)]
    return transfer::run(ip, req, out_dir, ctx).await;
    #[cfg(not(windows))]
    {
        let _ = (ip, req, out_dir, ctx);
        Err(AppError::new(ErrorCode::NotSupportedHere, "Windows only"))
    }
}

/// What Windows knows about an installed scanner.
#[derive(Debug, Clone, Default)]
struct Scanner {
    id: String,
    vendor: String,
    name: String,
    description: String,
    port: String,
}

/// Which one is the user's: the one whose texts mention its address, else one of this model.
fn choose(scanners: &[Scanner], ip: IpAddr) -> Option<&Scanner> {
    let address = ip.to_string();
    let in_address = |c: char| if ip.is_ipv4() { c.is_ascii_digit() || c == '.' } else { c.is_ascii_hexdigit() || c == ':' };
    let score = |s: &Scanner| {
        let texts = [&s.name, &s.description, &s.port, &s.id];
        let plain: String = [&s.vendor, &s.name, &s.description]
            .into_iter()
            .flat_map(|t| t.chars())
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_uppercase())
            .collect();
        let here = texts.iter().any(|t| t.split(|c| !in_address(c)).any(|part| part == address));
        let model = if plain.contains("DCP1610W") { 2 } else { u32::from(plain.contains("DCP1610")) };
        match (here && plain.contains("BROTHER"), model) {
            (true, _) => 10 + model,
            (false, m) => m,
        }
    };
    // The first of equals, so that repeated scans use the same one.
    scanners.iter().rev().max_by_key(|s| score(s)).filter(|s| score(s) > 0)
}

/// Values that a driver accepts for a setting.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Range {
    min: i32,
    nominal: i32,
    max: i32,
    step: i32,
}

impl Range {
    /// The largest accepted value that is not above `value`, or the minimum.
    fn fit(self, value: i32) -> i32 {
        let step = self.step.max(1);
        let value = value.min(self.max).max(self.min);
        self.min + (value - self.min) / step * step
    }

    /// From our 0..=100, where 50 is neutral, to the driver's scale.
    fn level(self, percent: u8) -> i32 {
        let offset = i32::from(percent.min(100)) - 50;
        let room = if offset < 0 { self.nominal - self.min } else { self.max - self.nominal };
        self.fit((i64::from(self.nominal) + i64::from(room) * i64::from(offset) / 50) as i32)
    }
}

/// Size of the scanned area in pixels.
fn extent(tenth_mm: u32, dpi: u32) -> i32 {
    ((tenth_mm * dpi + 127) / 254) as i32
}

/// The supported resolution to use: the lowest that is at least as good, else the best there is.
fn resolution(wanted: i32, supported: &[i32]) -> Option<i32> {
    let better = supported.iter().copied().filter(|r| *r >= wanted).min();
    better.or_else(|| supported.iter().copied().filter(|r| *r > 0).max())
}

fn error_code(hresult: i32) -> ErrorCode {
    match hresult as u32 {
        // Busy, warming up, locked by another program, reserved by another computer.
        0x8021_0006 | 0x8021_0007 | 0x8021_000D | 0x8021_0013 => ErrorCode::Busy,
        // Offline, no communication.
        0x8021_0005 | 0x8021_000A => ErrorCode::Unreachable,
        0x8021_0010 => ErrorCode::CoverOpen,
        0x8021_0003 => ErrorCode::NoPaper,
        // Jam, paper problem, several sheets at once.
        0x8021_0002 | 0x8021_0004 | 0x8021_0014 => ErrorCode::PaperJam,
        // No device available; class not registered; service missing or disabled.
        0x8021_0015 | 0x8004_0154 | 0x8007_0422 | 0x8007_0424 => ErrorCode::DriverMissing,
        // The WIA service went away: disconnected, unavailable, call failed.
        0x8001_0108 | 0x8007_06BA | 0x8007_06BE => ErrorCode::ConnectionLost,
        // Disk full, write fault, medium full.
        0x8007_0070 | 0x8003_001D | 0x8003_0070 => ErrorCode::FileAccess,
        0x8007_000E => ErrorCode::Internal,
        _ => ErrorCode::Protocol,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scanner(id: &str, vendor: &str, name: &str, port: &str) -> Scanner {
        Scanner { id: id.into(), vendor: vendor.into(), name: name.into(), port: port.into(), ..Default::default() }
    }

    #[test]
    fn chooses_the_users_scanner() {
        let ip: IpAddr = [192, 168, 1, 5].into();
        let pick = |list: &[Scanner]| choose(list, ip).map(|s| s.id.clone());
        let canon = scanner("canon", "Canon", "Canon LiDE 300 at 192.168.1.5", "");
        let mfc = scanner("mfc", "Brother", "MFC-L2710DW LAN", "");
        let usb = scanner("usb", "Brother", "DCP-1610W", r"\\.\Usbscan0");
        let series = scanner("series", "Brother Industries", "DCP-1610 series", "");
        let near = scanner("near", "Brother", "DCP-1610W LAN", "192.168.1.50");
        let here = scanner("here", "Brother", "Scanner in the office", "http://192.168.1.5:80/wsd");

        assert_eq!(pick(&[]), None);
        assert_eq!(pick(&[canon.clone(), mfc.clone()]), None);
        assert_eq!(pick(&[canon.clone(), series.clone()]).as_deref(), Some("series"));
        assert_eq!(pick(&[series.clone(), usb.clone(), near.clone()]).as_deref(), Some("usb"));
        assert_eq!(pick(&[near, usb, here, series]).as_deref(), Some("here"));
    }

    #[test]
    fn scans_the_whole_sheet() {
        let size = |paper: PaperSize, dpi| {
            let (w, h) = paper.size_tenth_mm();
            (extent(w, dpi), extent(h, dpi))
        };
        assert_eq!(size(PaperSize::A4, 300), (2480, 3508));
        assert_eq!(size(PaperSize::A4, 100), (827, 1169));
        assert_eq!(size(PaperSize::Letter, 600), (5100, 6600));
        assert_eq!(size(PaperSize::A6, 150), (620, 874));
    }

    #[test]
    fn settings_stay_within_what_the_driver_accepts() {
        let range = Range { min: -1000, nominal: 0, max: 1000, step: 1 };
        assert_eq!([0, 25, 50, 75, 100, 255].map(|p| range.level(p)), [-1000, -500, 0, 500, 1000, 1000]);
        let uneven = Range { min: 0, nominal: 100, max: 255, step: 5 };
        assert_eq!([0, 50, 75, 100].map(|p| uneven.level(p)), [0, 100, 175, 255]);
        // The glass is shorter than Legal paper, and the driver wants multiples of 8.
        let height = Range { min: 32, nominal: 3507, max: 3507, step: 8 };
        assert_eq!(height.fit(4200), 3504);
        assert_eq!(height.fit(1), 32);
        let odd = Range { min: 0, nominal: 0, max: 10, step: 0 };
        assert_eq!(odd.fit(7), 7);
    }

    #[test]
    fn picks_a_resolution_the_driver_has() {
        let all = [100, 200, 300, 600, 1200];
        assert_eq!(resolution(300, &all), Some(300));
        assert_eq!(resolution(150, &all), Some(200));
        assert_eq!(resolution(600, &[75, 300]), Some(300));
        assert_eq!(resolution(300, &[]), None);
    }

    #[test]
    fn explains_driver_errors() {
        for (code, expected) in [
            (0x8021_0006_u32, ErrorCode::Busy),
            (0x8021_0010, ErrorCode::CoverOpen),
            (0x8021_0005, ErrorCode::Unreachable),
            (0x8021_0003, ErrorCode::NoPaper),
            (0x8021_0002, ErrorCode::PaperJam),
            (0x8021_0015, ErrorCode::DriverMissing),
            (0x8007_0422, ErrorCode::DriverMissing),
            (0x8007_06BA, ErrorCode::ConnectionLost),
            (0x8021_0001, ErrorCode::Protocol),
        ] {
            assert_eq!(error_code(code as i32), expected, "{code:#x}");
        }
    }
}
