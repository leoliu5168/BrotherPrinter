//! The messages between Rust and `android/src/main/java/tw/swiftprint/device`.
use crate::{DeviceEvent, WifiInfo};
use bp_types::{ErrorCode, WifiLink};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Wifi {
    #[serde(flatten)]
    link: WifiLink,
    needs_permission: bool,
}

impl From<Wifi> for WifiInfo {
    fn from(w: Wifi) -> Self {
        Self { link: w.link, needs_permission: w.needs_permission }
    }
}

#[derive(Serialize, Deserialize)]
pub struct Paths<P> {
    pub paths: P,
}

#[derive(Deserialize)]
pub struct Place {
    pub place: String,
}

#[derive(Deserialize)]
pub struct Enabled {
    pub enabled: Option<bool>,
}

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "camelCase")]
pub enum Event {
    WifiChanged { wifi: Wifi },
    Incoming(Paths<Vec<PathBuf>>),
    Visible { visible: bool },
    CancelJob { id: String },
    Closed {},
}

impl From<Event> for DeviceEvent {
    fn from(e: Event) -> Self {
        match e {
            Event::WifiChanged { wifi } => Self::WifiChanged(wifi.into()),
            Event::Incoming(p) => Self::Incoming(p.paths),
            Event::Visible { visible } => Self::Visible(visible),
            Event::CancelJob { id } => Self::CancelJob(id),
            Event::Closed {} => Self::Closed,
        }
    }
}

/// Kotlin names our error codes; anything Tauri itself reports has none.
pub fn error_code(name: Option<String>) -> ErrorCode {
    name.and_then(|n| serde_json::from_value(n.into()).ok()).unwrap_or(ErrorCode::Internal)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(json: &str) -> DeviceEvent {
        serde_json::from_str::<Event>(json).unwrap().into()
    }

    #[test]
    fn understands_what_kotlin_sends() {
        let full = r#"{"event":"wifiChanged","wifi":{"ssid":"家","signal":80,"band":"5 GHz","ip":"192.168.1.7","needsPermission":false}}"#;
        let DeviceEvent::WifiChanged(wifi) = event(full) else { panic!() };
        assert_eq!(wifi.link.ssid.as_deref(), Some("家"));
        assert_eq!((wifi.link.signal, wifi.link.band.as_deref()), (Some(80), Some("5 GHz")));
        assert_eq!(wifi.link.ip, Some("192.168.1.7".parse().unwrap()));

        // Unknown values are left out, not sent as null.
        let DeviceEvent::WifiChanged(wifi) = event(r#"{"event":"wifiChanged","wifi":{"needsPermission":true}}"#) else { panic!() };
        assert_eq!(wifi, WifiInfo { link: WifiLink::default(), needs_permission: true });

        assert!(matches!(event(r#"{"event":"incoming","paths":["/a/b.pdf"]}"#), DeviceEvent::Incoming(p) if p == [PathBuf::from("/a/b.pdf")]));
        assert!(matches!(event(r#"{"event":"visible","visible":false}"#), DeviceEvent::Visible(false)));
        assert!(matches!(event(r#"{"event":"cancelJob","id":"job-1"}"#), DeviceEvent::CancelJob(id) if id == "job-1"));
    }

    #[test]
    fn knows_the_error_codes_kotlin_uses() {
        for (name, code) in [
            ("fileAccess", ErrorCode::FileAccess),
            ("notSupportedHere", ErrorCode::NotSupportedHere),
            ("cancelled", ErrorCode::Cancelled),
        ] {
            assert_eq!(error_code(Some(name.into())), code);
        }
        assert_eq!(error_code(None), ErrorCode::Internal);
        assert_eq!(error_code(Some("RESULT_PENDING".into())), ErrorCode::Internal);
    }
}
