//! The class driver from Microsoft, for a Windows that no longer brings it.
//!
//! Up to Windows 10 1803 "Brother Laser Type1 Class Driver" was part of Windows. Since then it is
//! published by Microsoft for Windows Update and in the Microsoft Update Catalog, where everybody
//! may download it. Setup fetches exactly one of the files below: the address and the SHA-256 are
//! fixed here, so nothing that a server, a proxy or a redirect sends can put another file in its
//! place, and the elevated copy still checks Microsoft's signature on the driver's catalog.
use super::inf::Arch;

/// One file of the Microsoft Update Catalog.
pub struct Cabinet {
    pub url: &'static str,
    pub size: u32,
    /// The catalog's download page shows the same value in base64.
    pub sha256: &'static str,
}

/// Looked up on 2026-12-25 at https://www.catalog.update.microsoft.com, search "brother laser type1
/// class driver": "Brother - Printer - 10.0.17119.1", update a19f51ce-5133-4351-a08f-f9de661d2731,
/// for Windows 10 1803 and later, AMD64. Contains prnbrcl1.inf, signed for "2:10.0", which covers
/// Windows 10, 11 and the servers alike.
const X64: Cabinet = Cabinet {
    url: "https://catalog.s.download.windowsupdate.com/d/msdownload/update/driver/drvs/2018/06/drivers_29784e09ffe7a64414471965cb7525b659cfbdaa.cab",
    size: 3_960_031,
    sha256: "bdb09de26a20949aba16a1ab182f922e856ca8ffd8e7f48d774439f55de86044",
};

/// The same for ARM64: "Brother - Printer - 10.0.17117.1", 2f325546-1060-4b8f-99ce-95302339b3b6.
const ARM64: Cabinet = Cabinet {
    url: "https://catalog.s.download.windowsupdate.com/d/msdownload/update/driver/drvs/2018/06/drivers_7bd6377d3ce025de25e7172b6a64c169e0a7bb3b.cab",
    size: 3_781_894,
    sha256: "46639a519dbd348b219d34c57493ff686f761f88c6bd52dc59346b3f53ee2c92",
};

pub fn cabinet(arch: Arch) -> Option<&'static Cabinet> {
    match arch {
        Arch::X64 => Some(&X64),
        Arch::Arm64 => Some(&ARM64),
        Arch::X86 => None,
    }
}

impl Cabinet {
    /// For people: `3.8 MB`.
    pub fn size_text(&self) -> String {
        format!("{:.1} MB", f64::from(self.size) / f64::from(1 << 20))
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
        for arch in [Arch::X64, Arch::Arm64] {
            let file = cabinet(arch).unwrap();
            let (host, path) = trusted_address(file.url).unwrap();
            assert_eq!(host, "catalog.s.download.windowsupdate.com");
            assert!(path.ends_with(".cab") && file.size < 8 << 20);
            assert!(file.sha256.len() == 64 && file.sha256.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
        }
        assert_eq!(cabinet(Arch::X64).unwrap().size_text(), "3.8 MB");
        assert_eq!(hex(&[0, 0xab]), "00ab");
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
