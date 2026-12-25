//! What the driver wants to know about the machine. The numbers come from the registry values that
//! the driver's own INF file writes into `DeviceData`; the ones below stand in for missing values.
//! The layouts are those the driver reads.
use std::ffi::c_void;

pub trait Settings {
    fn number(&self, name: &str) -> Option<u32>;
}

/// Sizes in 1/1000 inch, times in milliseconds.
#[repr(C)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caps {
    pub firmware: [u16; 26],
    pub device_bed: [u32; 2],
    pub device_feeder: [u32; 2],
    pub bed: [u32; 2],
    pub feeder: [u32; 2],
    pub feeder_side: u32,
    pub bed_side: u32,
    pub bed_top: u32,
    /// 1 feeder, 2 flatbed, 4 both sides.
    pub sources: u32,
    pub max_pages: u32,
    pub optical: [u32; 2],
    pub scan_time: u32,
    pub warm_up_time: u32,
    pub data_type: u32,
    pub max_resolution: u32,
    /// How many entries of [`RESOLUTIONS`] the driver offers.
    pub resolutions: u32,
    pub calibration: u32,
    pub open_time: u32,
    pub gray_correction: *const c_void,
}

const _: () = assert!(size_of::<Caps>() == 0x98 || cfg!(not(target_pointer_width = "64")));

/// Which jobs the scan key of the machine may start.
#[repr(C)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Events(pub [u32; 11]);

/// For `ResoType` 2, the others have 500 dpi as well.
pub static RESOLUTIONS: [u32; 12] = [100, 150, 200, 300, 400, 600, 1200, 2400, 4800, 9600, 19200, 0];
pub static RESOLUTIONS_500: [u32; 12] = [100, 150, 200, 300, 400, 500, 600, 1200, 2400, 4800, 9600, 19200];

impl Caps {
    pub fn read(from: &dyn Settings) -> Self {
        let number = |name: &str, otherwise: u32| from.number(name).unwrap_or(otherwise);
        let mut firmware = [0; 26];
        for (to, from) in firmware.iter_mut().zip("1.0".encode_utf16()) {
            *to = from;
        }
        let side = |value: Option<u32>| match value {
            Some(1) => 0,
            Some(3) => 2,
            _ => 1,
        };
        let mut sources = match number("DocHandling", 1) {
            n @ (2 | 3) => n,
            _ => 1,
        };
        if sources & 1 == 1 && from.number("DuplexScn") == Some(1) {
            sources |= 4;
        }
        let mut resolutions = number("MaxResoNo", 0).min(12);
        if without_500(from) && resolutions >= 6 {
            resolutions -= 1;
        }
        Self {
            firmware,
            device_bed: [number("DevBedWidth", 8500), number("DevBedHeight", 11693)],
            device_feeder: [number("DevFeederWidth", 8500), number("DevFeederHeight", 14000)],
            bed: [number("BedDocWidth", 8189), number("BedDocHeight", 11456)],
            feeder: [number("FeederDocWidth", 8189), number("FeederDocHeight", 13685)],
            feeder_side: side(from.number("FeederReg")),
            bed_side: side(from.number("BedHReg")),
            bed_top: match from.number("BedVReg") {
                Some(2) => 1,
                Some(3) => 2,
                _ => 0,
            },
            sources,
            max_pages: number("DocMaxPages", 30),
            optical: [number("OpticalResoX", 300), number("OpticalResoY", 600)],
            scan_time: number("MaxScanTime", 600_000),
            warm_up_time: number("MaxWarmupTime", 10_000),
            data_type: if from.number("ScannerType") == Some(2) { 3 } else { 2 },
            max_resolution: number("MaxResoVal", 600).min(9600),
            resolutions,
            calibration: number("TGcaribration", 0),
            open_time: number("OpenTimeout", 360_000),
            gray_correction: std::ptr::null(),
        }
    }
}

fn without_500(from: &dyn Settings) -> bool {
    from.number("ResoType") == Some(2)
}

pub fn resolutions(from: &dyn Settings) -> &'static [u32; 12] {
    if without_500(from) {
        &RESOLUTIONS
    } else {
        &RESOLUTIONS_500
    }
}

impl Events {
    pub fn read(from: &dyn Settings) -> Self {
        let number = |name: &str, otherwise: u32| from.number(name).unwrap_or(otherwise);
        let two = match number("EventFile2", 0) {
            0 => number("EventCopyOneInN", 0),
            n => n,
        };
        Self([
            number("EventImage", 1),
            number("EventOcr", 1),
            number("EventEmail", 1),
            number("EventFile", 0),
            two,
            number("EventCopy", 0),
            number("EventColorCopy", 0),
            number("EventCopyNInOne", 0),
            number("EventOcrEmail", 0),
            number("EventPcFax", 0),
            number("EventColorPcFax", 0),
        ])
    }
}

/// Does the machine know this command? 0 and 1 are the resolution and scan commands.
pub fn knows(from: &dyn Settings, command: u32) -> bool {
    match command {
        0 | 1 => true,
        2 => from.number("Command-S") == Some(1),
        3 => from.number("Command-D") == Some(1),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::offset_of;

    struct Listed(&'static [(&'static str, u32)]);
    impl Settings for Listed {
        fn number(&self, name: &str) -> Option<u32> {
            self.0.iter().find(|(n, _)| *n == name).map(|(_, v)| *v)
        }
    }

    /// The section BrModel.AddReg of brimm14a.inf.
    const DCP_1610W: Listed = Listed(&[
        ("ScannerType", 2),
        ("DocHandling", 2),
        ("ResoType", 2),
        ("MaxResoNo", 8),
        ("OpticalResoX", 600),
        ("OpticalResoY", 1200),
        ("BedDocWidth", 8268),
        ("BedDocHeight", 11456),
        ("EventImage", 1),
        ("EventOcr", 0),
        ("EventEmail", 1),
        ("EventFile2", 1),
        ("Command-S", 1),
        ("Command-D", 1),
        ("BedHReg", 1),
    ]);

    #[test]
    fn a_dcp_1610w_is_described_as_a_flatbed_up_to_1200_dpi() {
        let caps = Caps::read(&DCP_1610W);
        assert_eq!((caps.sources, caps.bed_side, caps.data_type), (2, 0, 3));
        assert_eq!((caps.bed, caps.optical), ([8268, 11456], [600, 1200]));
        assert_eq!(resolutions(&DCP_1610W)[..caps.resolutions as usize], [100, 150, 200, 300, 400, 600, 1200]);
        assert_eq!(Events::read(&DCP_1610W).0, [1, 0, 1, 0, 1, 0, 0, 0, 0, 0, 0]);
        assert!((0..4).all(|n| knows(&DCP_1610W, n)) && !knows(&DCP_1610W, 4));
        assert!(!knows(&Listed(&[]), 2));
    }

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn the_layout_is_the_one_the_driver_reads() {
        assert_eq!(offset_of!(Caps, device_bed), 0x34);
        assert_eq!(offset_of!(Caps, bed), 0x44);
        assert_eq!(offset_of!(Caps, feeder_side), 0x54);
        assert_eq!(offset_of!(Caps, sources), 0x60);
        assert_eq!(offset_of!(Caps, optical), 0x68);
        assert_eq!(offset_of!(Caps, resolutions), 0x80);
        assert_eq!(offset_of!(Caps, open_time), 0x88);
        assert_eq!(offset_of!(Caps, gray_correction), 0x90);
        assert_eq!(size_of::<Events>(), 0x2c);
    }
}
