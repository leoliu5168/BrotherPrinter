//! Drivers from Microsoft, for a PC that has none.
//!
//! Brother gave Microsoft its original drivers for Windows Update. Everybody may download them from
//! the Microsoft Update Catalog, but no program can ask Windows Update for them unless Plug and
//! Play has found the machine. So setup fetches one of the files below itself: the address and the
//! SHA-256 are fixed here, nothing that a server, a proxy or a redirect sends can put another file
//! in its place, and the elevated copy still checks the signature on each driver's catalog.
//!
//! All were looked up on 2026-12-25 at https://www.catalog.update.microsoft.com.
use super::inf::Arch;
use super::model::Model;
use std::time::Duration;

/// One file of the Microsoft Update Catalog.
pub struct Cabinet {
    pub url: &'static str,
    pub size: u32,
    /// The catalog's download page shows the same value in base64.
    pub sha256: &'static str,
}

/// Search "Brother DCP-1610W": Brother's own printer driver (BRPRM14A.INF, 1.0.0.0, update
/// b01a51d2-34e6-437a-8926-46ceed8945c9) and scanner driver (brimm14a.inf, 1.0.2.2, update
/// 0a9bf42f-8b26-4bcd-bb52-a83ef576e0bb) in one file, for Windows 10 and 11, x86 and AMD64.
const BROTHER: Cabinet = Cabinet {
    url: "https://catalog.s.download.windowsupdate.com/c/msdownload/update/driver/drvs/2023/06/5ea07eda-a993-4c09-8914-6fc5680cd7dd_7fcbbf4be13696277ecf46b5aa69d321163e879c.cab",
    size: 34_228_975,
    sha256: "6f5fa1005da37c3b2e92e9ad4b6b5eeb7e22e4d40a5bec27e241d7182abd87b7",
};
/// The machines BROTHER is for.
const BROTHER_MODELS: [&str; 6] = ["DCP-1610W", "DCP-1610NW", "DCP-1618W", "MFC-1910W", "MFC-1910NW", "MFC-1919NW"];

/// Up to Windows 10 1803 "Brother Laser Type1 Class Driver" was part of Windows. Search "brother
/// laser type1 class driver": "Brother - Printer - 10.0.17119.1", update
/// a19f51ce-5133-4351-a08f-f9de661d2731, for Windows 10 1803 and later, AMD64. Contains
/// prnbrcl1.inf, signed for "2:10.0", which covers Windows 10, 11 and the servers alike.
const CLASS_X64: Cabinet = Cabinet {
    url: "https://catalog.s.download.windowsupdate.com/d/msdownload/update/driver/drvs/2018/06/drivers_29784e09ffe7a64414471965cb7525b659cfbdaa.cab",
    size: 3_960_031,
    sha256: "bdb09de26a20949aba16a1ab182f922e856ca8ffd8e7f48d774439f55de86044",
};

/// The same for ARM64: "Brother - Printer - 10.0.17117.1", 2f325546-1060-4b8f-99ce-95302339b3b6.
const CLASS_ARM64: Cabinet = Cabinet {
    url: "https://catalog.s.download.windowsupdate.com/d/msdownload/update/driver/drvs/2018/06/drivers_7bd6377d3ce025de25e7172b6a64c169e0a7bb3b.cab",
    size: 3_781_894,
    sha256: "46639a519dbd348b219d34c57493ff686f761f88c6bd52dc59346b3f53ee2c92",
};

/// What setup may download, best first.
#[derive(Clone, Copy, Default)]
pub struct Downloads {
    /// Made for the very model, printer and scanner together.
    pub exact: Option<&'static Cabinet>,
    /// Prints on the whole class of machines.
    pub class: Option<&'static Cabinet>,
}

impl Downloads {
    pub fn of(model: &Model, arch: Arch) -> Self {
        let class = match arch {
            Arch::X64 => Some(&CLASS_X64),
            Arch::Arm64 => Some(&CLASS_ARM64),
            Arch::X86 => None,
        };
        Self {
            exact: (arch == Arch::X64 && BROTHER_MODELS.contains(&model.as_str())).then_some(&BROTHER),
            class: class.filter(|_| model.has_class_driver()),
        }
    }
}

impl Cabinet {
    /// For people: `3.8 MB`.
    pub fn size_text(&self) -> String {
        format!("{:.1} MB", f64::from(self.size) / f64::from(1 << 20))
    }

    /// A line that is too slow for this is better used for something else: 256 KB a second, and a
    /// minute at least for finding the proxy and connecting.
    pub fn patience(&self) -> Duration {
        Duration::from_secs(u64::from(self.size >> 18) + 60)
    }
}

/// Why there is no file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    Offline(String),
    /// The server answered with this status instead of the file.
    Gone(u32),
    /// Something else than the file we know.
    Changed(String),
    Slow,
    Other(String),
}

impl Problem {
    pub fn text(&self) -> &'static str {
        match self {
            Problem::Offline(_) => "連不上 Microsoft 的下載網站",
            Problem::Gone(_) => "Microsoft 網站上已經沒有這個檔案",
            Problem::Changed(_) => "從 Microsoft 下載的檔案不正確，沒有使用",
            Problem::Slow => "從 Microsoft 下載太久，已經停止",
            Problem::Other(_) => "從 Microsoft 下載失敗",
        }
    }
}

/// Host and path of an address we are willing to follow, None for any other. Redirects come from
/// the network, so they are read narrowly: https on its own port, a plain host name of Microsoft's
/// download service, and a path of ordinary characters.
pub fn trusted_address(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.split_at(rest.find('/')?);
    let plain_host = host.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-'));
    let ours =
        [".windowsupdate.com", ".microsoft.com"].iter().any(|domain| host.strip_suffix(domain).is_some_and(|h| !h.is_empty()));
    let plain_path = path.len() <= 1024 && path.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'<' | b'>' | b'\\'));
    (plain_host && ours && plain_path).then_some((host, path))
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fixed_files_are_well_formed() {
        for file in [&BROTHER, &CLASS_X64, &CLASS_ARM64] {
            let (host, path) = trusted_address(file.url).unwrap();
            assert_eq!(host, "catalog.s.download.windowsupdate.com");
            assert!(path.ends_with(".cab") && file.size < 64 << 20);
            assert!(file.sha256.len() == 64 && file.sha256.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
        }
        assert_eq!((CLASS_X64.size_text().as_str(), BROTHER.size_text().as_str()), ("3.8 MB", "32.6 MB"));
        assert_eq!(CLASS_X64.patience(), Duration::from_secs(75));
        assert_eq!(hex(&[0, 0xab]), "00ab");
    }

    #[test]
    fn each_machine_gets_what_is_made_for_it() {
        let sizes = |model: &str, arch| {
            let files = Downloads::of(&Model::parse(model).unwrap(), arch);
            (files.exact.map(|f| f.size), files.class.map(|f| f.size))
        };
        assert_eq!(sizes("DCP-1610W", Arch::X64), (Some(BROTHER.size), Some(CLASS_X64.size)));
        assert_eq!(sizes("DCP-1610W", Arch::Arm64), (None, Some(CLASS_ARM64.size)));
        assert_eq!(sizes("DCP-1602", Arch::X64), (None, Some(CLASS_X64.size)));
        assert_eq!(sizes("MFC-1910W", Arch::X64), (Some(BROTHER.size), None));
        assert_eq!(sizes("HL-L2300D", Arch::X64), (None, None));
    }

    #[test]
    fn redirects_stay_with_microsoft() {
        assert_eq!(
            trusted_address("https://dl.delivery.mp.microsoft.com/a?b=1"),
            Some(("dl.delivery.mp.microsoft.com", "/a?b=1"))
        );
        for bad in [
            "http://download.windowsupdate.com/a.cab",
            "https://windowsupdate.com.evil.example/a",
            "https://evilwindowsupdate.com/a",
            "https://.microsoft.com/a",
            "https://download.microsoft.com:8443/a",
            "https://user@download.microsoft.com/a",
            "https://evil.example/https://download.microsoft.com/",
            "https://evil.example\\.microsoft.com/a",
            "https://evil.example#.microsoft.com/a",
            "https://download.microsoft.com/a b",
            "https://download.microsoft.com",
            "//download.microsoft.com/a",
            "/a.cab",
            "",
        ] {
            assert_eq!(trusted_address(bad), None, "{bad}");
        }
    }
}
