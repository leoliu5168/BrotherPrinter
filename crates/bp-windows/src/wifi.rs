//! The Wi-Fi this computer is on.
use bp_types::WifiLink;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct HostWifi {
    pub link: WifiLink,
    /// Windows 11 hides the name until location access is allowed for desktop apps.
    pub needs_permission: bool,
}

pub async fn host_wifi() -> HostWifi {
    HostWifi::default()
}
