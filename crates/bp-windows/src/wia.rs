//! Scanning through Brother's WIA driver, for when the direct protocol is not usable.
use bp_types::*;
use std::net::IpAddr;
use std::path::Path;

/// `DriverMissing` when there is no Brother scanner in Windows.
pub async fn wia_scan(_ip: IpAddr, _req: &ScanRequest, _out_dir: &Path, _ctx: &JobCtx) -> Result<Vec<ScannedPage>> {
    Err(AppError::new(ErrorCode::NotSupportedHere, "Windows only"))
}
