//! Which driver, queue and port belong to our printer. Pure decisions, no Win32.
use std::net::Ipv4Addr;

pub const DEFAULT_MODEL: &str = "DCP-1610W";
/// The Standard TCP/IP port's RAW port, the only one the machine prints on.
pub const RAW_PORT: u16 = 9100;

/// The rank of Windows' own driver for a whole class of machines: it prints, but any driver that
/// names the model knows more about it (toner saving, sleep, 1200 dpi modes).
pub const CLASS_DRIVER: u8 = 9;

/// A Brother model number such as `DCP-1610W`: prefix, dash, letters and digits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model(String);

impl Model {
    pub fn parse(text: &str) -> Option<Self> {
        let (family, number) = text.split_once('-')?;
        let ok = matches!(family, "DCP" | "MFC" | "HL" | "FAX")
            && (3..=10).contains(&number.len())
            && number.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            && number.bytes().filter(u8::is_ascii_digit).count() >= 3;
        ok.then(|| Self(text.to_string()))
    }

    /// Finds the number inside "Brother DCP-1610W series". This program exists for the DCP-1610W,
    /// so a printer that did not tell its model (added by address while asleep) is taken for one.
    pub fn of_printer(model: &str) -> Self {
        words(model).iter().find_map(|w| Self::parse(w)).unwrap_or_else(|| Self(DEFAULT_MODEL.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// `DCP-1610W` -> `DCP-1610`
    fn without_suffix(&self) -> &str {
        self.0.trim_end_matches(|c: char| c.is_ascii_alphabetic())
    }

    /// `DCP-1610W` -> `DCP-1600`, the name Brother gives the series.
    fn series(&self) -> String {
        let base = self.without_suffix();
        format!("{}00", &base[..base.len() - 2])
    }

    /// The driver Microsoft distributes for all machines with the device id "CID:Brother Laser
    /// Type1". It speaks the same raster language as we do: ESC*b1030M and XL2HB blocks.
    ///
    /// Machines report that id themselves; brlaser's list of real devices (brlaser.drv.in) has it
    /// for "DCP-1510 series" and "DCP-1600 series", both with CMD:PJL,XL2HB. Not for the HL-1110
    /// and HL-1200 series, which look alike but say "Type3", so nothing is assumed about others.
    fn class_driver(&self) -> Option<&'static str> {
        let digits = self.without_suffix().strip_prefix("DCP-")?;
        let known = digits.len() == 4 && (digits.starts_with("15") || digits.starts_with("16"));
        known.then_some("Brother Laser Type1 Class Driver")
    }

    /// The hardware id under which Brother's scanner driver knows the machine on the network, from
    /// its brimm14a.inf. The numbers are the machines' USB product ids.
    pub fn network_scanner_id(&self) -> Option<&'static str> {
        Some(match self.as_str() {
            "DCP-1610W" => "VID_04F9&PID_035B&NETSCN",
            "DCP-1610NW" => "VID_04F9&PID_035C&NETSCN",
            "MFC-1910W" => "VID_04F9&PID_035D&NETSCN",
            "MFC-1910NW" => "VID_04F9&PID_035E&NETSCN",
            "DCP-1618W" => "VID_04F9&PID_0360&NETSCN",
            "MFC-1919NW" => "VID_04F9&PID_0361&NETSCN",
            _ => return None,
        })
    }

    pub fn has_class_driver(&self) -> bool {
        self.class_driver().is_some()
    }

    /// How well a driver called `name` fits: 0 is best, None is another machine's driver.
    pub fn rank(&self, name: &str) -> Option<u8> {
        if self.class_driver().is_some_and(|class| class.eq_ignore_ascii_case(name.trim())) {
            return Some(CLASS_DRIVER);
        }
        let words = words(name);
        if words.iter().any(|w| w.contains("FAX")) && !self.0.starts_with("FAX") {
            return None;
        }
        let series = self.series();
        let rank = |w: &String| match w.as_str() {
            w if w == self.0 => Some(0),
            w if w == self.without_suffix() => Some(1),
            w if w == series => Some(2),
            // Regional variants of the same machine: DCP-1610WE, DCP-1610WR.
            w if w.starts_with(&self.0) => Some(3),
            _ => None,
        };
        words.iter().filter_map(rank).min()
    }

    /// The best fitting name of a list, with its rank.
    pub fn best<'a>(&self, names: impl IntoIterator<Item = &'a String>) -> Option<(u8, &'a String)> {
        names.into_iter().filter_map(|n| self.rank(n).map(|r| (r, n))).min()
    }
}

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '-').map(str::to_ascii_uppercase).collect()
}

// ------------------------------------------------------------------ queues ---

/// What a queue prints through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    /// Standard TCP/IP port. `host` is an address, or a name Windows looks up on every job.
    Tcp { host: String, port: u16, snmp: bool },
    /// "Web Services for Devices": found by Windows itself, breaks when the address changes.
    Wsd,
    /// USB, file, another vendor's monitor...
    Other,
}

impl Link {
    pub fn address(&self) -> Option<Ipv4Addr> {
        match self {
            Link::Tcp { host, .. } => host.trim().parse().ok(),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Queue {
    pub name: String,
    pub driver: String,
    pub port: String,
    pub link: Link,
    /// "Use printer offline" is ticked.
    pub work_offline: bool,
    /// PRINTER_STATUS_* bits.
    pub status: u32,
}

const PRINTER_PAUSED: u32 = 0x1;
const PRINTER_OFFLINE: u32 = 0x80;

impl Queue {
    pub fn paused(&self) -> bool {
        self.status & PRINTER_PAUSED != 0
    }
    /// Windows believes the printer is gone, usually because its SNMP question was not answered.
    pub fn reported_offline(&self) -> bool {
        self.status & PRINTER_OFFLINE != 0
    }
    pub fn accepts_jobs(&self) -> bool {
        !self.work_offline && !self.paused() && !self.reported_offline()
    }
    /// Nothing to repair: right address, right protocol port, no status queries that take it offline.
    pub fn is_wired_to(&self, ip: Ipv4Addr) -> bool {
        self.link.address() == Some(ip) && matches!(self.link, Link::Tcp { port: RAW_PORT, snmp: false, .. })
    }
    /// May this program change the queue? The elevated helper asks before touching anything.
    pub fn belongs_to(&self, model: &Model, ip: Option<Ipv4Addr>) -> bool {
        let here = ip.is_some() && self.link.address() == ip;
        match model.rank(&self.driver) {
            // The class driver may serve another Brother machine; it takes more to call it ours.
            Some(CLASS_DRIVER) => here || is_our_port_name(&self.port) || model.rank(&self.name).is_some(),
            Some(_) => true,
            None => here && words(&self.driver).iter().any(|w| w == "BROTHER"),
        }
    }
    /// Is `driver` made more closely for the machine than the one in use?
    pub fn would_gain_from(&self, driver: &str, model: &Model) -> bool {
        let rank = |name: &str| model.rank(name).unwrap_or(u8::MAX);
        rank(driver) < rank(&self.driver)
    }
}

/// The queue that is meant to print to our printer, also when its address is out of date.
pub fn pick_queue<'a>(queues: &'a [Queue], model: &Model, ip: Option<Ipv4Addr>) -> Option<&'a Queue> {
    let score = |q: &Queue| match &q.link {
        _ if ip.is_some() && q.link.address() == ip => 3,
        Link::Tcp { .. } => 2,
        Link::Wsd => 1,
        Link::Other => 0,
    };
    let ours = queues.iter().filter(|q| q.belongs_to(model, ip) && !words(&q.name).iter().any(|w| w.contains("FAX")));
    // "(Copy 1)" and "(複製 1)" have longer names than the original.
    ours.max_by_key(|q| (score(q), std::cmp::Reverse(q.name.chars().count())))
}

/// The queue setup may take over. One that prints over USB still works and is left alone.
pub fn pick_reusable<'a>(queues: &'a [Queue], model: &Model, ip: Ipv4Addr) -> Option<&'a Queue> {
    pick_queue(queues, model, Some(ip)).filter(|q| q.link != Link::Other)
}

/// Characters Windows refuses in a printer name, plus what makes it hard to type.
pub fn is_valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= 120
        && name.trim() == name
        && !name.chars().any(|c| c.is_control() || matches!(c, '\\' | ',' | '!' | '"' | '/'))
}

pub fn clean_name(name: &str, model: &Model) -> String {
    let name: String = name.chars().map(|c| if c.is_control() || "\\,!\"/".contains(c) { ' ' } else { c }).take(80).collect();
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        format!("Brother {}", model.as_str())
    } else {
        name
    }
}

/// `wanted`, or a variation when another printer already has that name.
pub fn free_name(wanted: &str, queues: &[Queue]) -> String {
    let taken = |name: &str| queues.iter().any(|q| q.name.eq_ignore_ascii_case(name));
    let candidates = std::iter::once(wanted.to_string())
        .chain(std::iter::once(format!("{wanted} (Wi-Fi)")))
        .chain((2..).map(|n| format!("{wanted} (Wi-Fi {n})")));
    candidates.into_iter().find(|name| !taken(name)).expect("endless")
}

// ------------------------------------------------------------------- ports ---

const PORT_PREFIX: &str = "SwiftPrint-";

/// Named after the machine, not its address, so the name stays true when DHCP moves it.
pub fn port_name(serial_or_mac: Option<&str>, ip: Ipv4Addr) -> String {
    let id: String = serial_or_mac.unwrap_or_default().chars().filter(char::is_ascii_alphanumeric).take(32).collect();
    if id.is_empty() {
        format!("{PORT_PREFIX}{ip}")
    } else {
        format!("{PORT_PREFIX}{}", id.to_ascii_uppercase())
    }
}

pub fn is_our_port_name(name: &str) -> bool {
    name.strip_prefix(PORT_PREFIX).is_some_and(|id| {
        (1..=40).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'.')
    })
}

/// Is the port called after an address that is not the printer's (any more)? Such a port is better
/// replaced than changed: "192.168.1.23" printing to .57 would puzzle everybody.
pub fn names_other_address(port: &str, ip: Ipv4Addr) -> bool {
    let name = port.strip_prefix(PORT_PREFIX).or_else(|| port.strip_prefix("IP_")).unwrap_or(port);
    // Windows adds "_1" when a name is taken.
    let name = name.split('_').next().unwrap_or(name);
    name.parse::<Ipv4Addr>().is_ok_and(|named| named != ip)
}

/// A single machine's address: what a printer can have.
pub fn is_host_address(ip: Ipv4Addr) -> bool {
    !(ip.is_unspecified() || ip.is_loopback() || ip.is_multicast() || ip.octets()[0] == 0 || ip.octets()[0] >= 240)
}

// -------------------------------------------------------------------- jobs ---

#[derive(Debug, Clone, Copy)]
pub struct Job {
    pub id: u32,
    /// JOB_STATUS_* bits.
    pub status: u32,
    pub age_secs: u64,
}

impl Job {
    pub fn finished(&self) -> bool {
        const PRINTED: u32 = 0x80;
        const COMPLETE: u32 = 0x1000;
        const DELETING: u32 = 0x4;
        self.status & (PRINTED | COMPLETE) != 0 && self.status & DELETING == 0
    }
    /// Will not move by itself: paused, failed, stuck while being deleted, or waiting for minutes.
    pub fn stuck(&self) -> bool {
        const NEVER_MOVES: u32 = 0x1 | 0x2 | 0x4 | 0x20 | 0x200 | 0x400;
        const SPOOLING: u32 = 0x8;
        const PRINTING: u32 = 0x10;
        let patience = if self.status & (SPOOLING | PRINTING) != 0 { 15 * 60 } else { 3 * 60 };
        !self.finished() && (self.status & NEVER_MOVES != 0 || self.age_secs > patience)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> Model {
        Model::of_printer("Brother DCP-1610W series")
    }
    fn queue(name: &str, driver: &str, link: Link) -> Queue {
        Queue { name: name.into(), driver: driver.into(), port: String::new(), link, work_offline: false, status: 0 }
    }
    fn tcp(host: &str) -> Link {
        Link::Tcp { host: host.into(), port: 9100, snmp: false }
    }
    const IP: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 57);

    #[test]
    fn finds_the_model_number() {
        assert_eq!(model().as_str(), "DCP-1610W");
        assert_eq!(Model::of_printer("MFC-L2700DW").as_str(), "MFC-L2700DW");
        assert_eq!(Model::of_printer("Brother").as_str(), "DCP-1610W");
        for bad in ["DCP-", "DCP-16", "XYZ-1610W", "DCP-1610w", "DCP-1610W x", "DCP-1610;calc", "DCP"] {
            assert_eq!(Model::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn prefers_the_exact_driver_then_the_series() {
        let names =
            ["Brother DCP-1600 series", "Brother DCP-1610WE Printer", "Brother DCP-1610W series", "Brother HL-1210W series"]
                .map(String::from);
        assert_eq!(model().best(&names).unwrap().1, "Brother DCP-1610W series");
        assert_eq!(model().best(&names[..2]).unwrap().1, "Brother DCP-1600 series");
        assert_eq!(model().best(&names[1..2]).unwrap().0, 3);
        assert_eq!(model().best(&names[3..]), None);
        for other in ["Brother PC-FAX DCP-1610W", "Generic / Text Only", "Brother MFC-1610W", "Brother DCP-1615NW series", ""] {
            assert_eq!(model().rank(other), None, "{other}");
        }
    }

    #[test]
    fn picks_the_queue_at_the_address_then_any_network_queue() {
        let ours = "Brother DCP-1610W series";
        let all = [
            queue("USB one", ours, Link::Other),
            queue("WSD one", ours, Link::Wsd),
            queue("Brother DCP-1610W (Copy 1)", ours, tcp("192.168.1.23")),
            queue("Brother DCP-1610W", ours, tcp("192.168.1.23")),
            queue("Other brand here", "HP LaserJet", tcp("192.168.1.57")),
            queue("Series driver", "Brother HL-1110 series", tcp("192.168.1.57")),
        ];
        assert_eq!(pick_queue(&all, &model(), Some(IP)).unwrap().name, "Series driver");
        assert_eq!(pick_queue(&all[..5], &model(), Some(IP)).unwrap().name, "Brother DCP-1610W");
        assert_eq!(pick_queue(&all[..2], &model(), None).unwrap().name, "WSD one");
        assert_eq!(pick_queue(&all[..1], &model(), None).unwrap().name, "USB one");
        assert!(pick_reusable(&all[..1], &model(), IP).is_none());
        assert!(pick_queue(&all[4..5], &model(), Some(IP)).is_none());
        assert!(!all[5].belongs_to(&model(), None));
    }

    #[test]
    fn the_class_driver_is_the_last_choice_and_only_for_known_machines() {
        const CLASS: &str = "Brother Laser Type1 Class Driver";
        let names = [CLASS, "Brother DCP-1600 series"].map(String::from);
        assert_eq!(model().best(&names).unwrap().1, "Brother DCP-1600 series");
        assert_eq!(model().best(&names[..1]).unwrap().0, CLASS_DRIVER);
        assert_eq!(model().rank("Brother Laser Leg Type1 Class Driver"), None);
        for (other, known) in
            [("DCP-1510", true), ("DCP-1612W", true), ("HL-1210W", false), ("DCP-L2540DW", false), ("DCP-7055", false)]
        {
            assert_eq!(Model::parse(other).unwrap().rank(CLASS).is_some(), known, "{other}");
        }

        // On another address it may well be another Brother printer's queue.
        let mut q = queue("Brother HL-L2300D", CLASS, tcp("192.168.1.99"));
        assert!(!q.belongs_to(&model(), Some(IP)));
        q.port = "SwiftPrint-0080927AF1C2".into();
        assert!(q.belongs_to(&model(), Some(IP)));
        assert!(queue("Brother DCP-1610W", CLASS, tcp("192.168.1.99")).belongs_to(&model(), Some(IP)));
        assert!(queue("Office", CLASS, tcp("192.168.1.57")).belongs_to(&model(), Some(IP)));

        assert!(q.would_gain_from("Brother DCP-1610W series", &model()) && !q.would_gain_from(CLASS, &model()));
        assert!(!queue("q", "Brother DCP-1610W series", Link::Wsd).would_gain_from(CLASS, &model()));
        assert!(queue("q", "HP LaserJet", Link::Wsd).would_gain_from(CLASS, &model()));
    }

    #[test]
    fn names_never_collide_and_never_break_windows() {
        let queues = [queue("brother dcp-1610w", "x", Link::Other), queue("Brother DCP-1610W (Wi-Fi)", "x", Link::Other)];
        assert_eq!(free_name("Brother DCP-1610W", &queues), "Brother DCP-1610W (Wi-Fi 2)");
        assert_eq!(free_name("Brother DCP-1610W", &[]), "Brother DCP-1610W");
        assert_eq!(clean_name("客廳, \\印表機!\n", &model()), "客廳 印表機");
        assert_eq!(clean_name(" ,! ", &model()), "Brother DCP-1610W");
        assert!(is_valid_name(&clean_name(&"很長".repeat(200), &model())));
        for bad in ["", " x", "x ", "a,b", "a\\b", "a!b", "a\nb", "\\\\server\\printer", "a\"b"] {
            assert!(!is_valid_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn port_names_follow_the_machine() {
        assert_eq!(port_name(Some("00:80:92:7a:f1:c2"), IP), "SwiftPrint-0080927AF1C2");
        assert_eq!(port_name(None, IP), "SwiftPrint-192.168.1.57");
        assert_eq!(port_name(Some("--"), IP), "SwiftPrint-192.168.1.57");
        assert!(is_our_port_name(&port_name(Some("E12345-F6N"), IP)) && is_our_port_name(&port_name(None, IP)));
        for bad in ["SwiftPrint-", "IP_192.168.1.57", "SwiftPrint-a,b", "SwiftPrint-A\\B", "LPT1:"] {
            assert!(!is_our_port_name(bad), "{bad}");
        }
        for other in ["192.168.1.23", "IP_192.168.1.23", "192.168.1.23_1", "SwiftPrint-192.168.1.23"] {
            assert!(names_other_address(other, IP), "{other}");
        }
        assert!(!names_other_address("IP_192.168.1.57", IP) && !names_other_address("BRW0080927AF1C2", IP));
        for bad in ["0.0.0.0", "0.1.2.3", "127.0.0.1", "224.0.0.1", "255.255.255.255", "240.0.0.1"] {
            assert!(!is_host_address(bad.parse().unwrap()), "{bad}");
        }
        assert!(is_host_address(IP));
    }

    #[test]
    fn wired_means_nothing_left_to_repair() {
        let mut q = queue("q", "Brother DCP-1610W series", tcp("192.168.1.57"));
        assert!(q.is_wired_to(IP) && q.accepts_jobs());
        q.link = Link::Tcp { host: "192.168.1.57".into(), port: 9100, snmp: true };
        assert!(!q.is_wired_to(IP));
        q.status = 0x80;
        assert!(!q.accepts_jobs());
    }

    #[test]
    fn tells_stuck_jobs_from_slow_ones() {
        let job = |status, age_secs| Job { id: 1, status, age_secs };
        assert!(!job(0, 10).stuck());
        assert!(job(0, 200).stuck());
        assert!(!job(0x10, 200).stuck() && job(0x10, 1000).stuck());
        assert!(job(0x2, 0).stuck() && job(0x1, 0).stuck() && job(0x4, 0).stuck());
        assert!(!job(0x80, 1000).stuck());
        assert!(job(0x84, 0).stuck());
    }
}
