//! The missing piece that lets every Windows program scan over Wi-Fi.
//!
//! Brother's scanner driver for the DCP-1610W and its sisters is in Microsoft's update catalog.
//! It holds all of the driver but one small library: the one that carries the bytes to a machine on
//! the network. The driver loads that library by the name in its device's registry key
//! (`DeviceData\STIFILE`) and calls 18 plain functions, which mirror Microsoft's documented
//! `IStiUSD` interface. This crate is such a library, written from scratch: a TCP connection to the
//! scanner's port, and a table of what the machine can do, read from the same registry key.
//!
//! It runs inside the Windows Image Acquisition service, so nothing in here may panic or block for
//! long, and there are no dependencies.
pub mod caps;
#[cfg(windows)]
mod exports;
pub mod link;

/// Value in `DeviceData`: the machine's IPv4 address as text.
pub const ADDRESS_VALUE: &str = "SwiftPrintAddress";
/// Value in `DeviceData`, for tests only: another port than 54921.
pub const PORT_VALUE: &str = "SwiftPrintPort";
/// Value in `DeviceData` that names this library.
pub const LIBRARY_VALUE: &str = "STIFILE";
pub const SCAN_PORT: u16 = 54921;
