//! The Wi-Fi this computer is on.
#![cfg_attr(not(windows), allow(dead_code))]
use bp_types::WifiLink;
use std::net::IpAddr;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct HostWifi {
    pub link: WifiLink,
    /// Windows 11 hides the name until location access is allowed for desktop apps.
    pub needs_permission: bool,
}

/// Answers within 1.5 s with whatever is known by then, and never makes Windows ask the user for
/// location access. Without Wi-Fi there is at most the address of the wired network.
pub async fn host_wifi() -> HostWifi {
    #[cfg(windows)]
    return native::query().await;
    #[cfg(not(windows))]
    HostWifi::default()
}

fn band(mhz: u32) -> Option<&'static str> {
    match mhz {
        2400..=2500 => Some("2.4 GHz"),
        4900..=5924 => Some("5 GHz"),
        5925..=7125 => Some("6 GHz"),
        _ => None,
    }
}

/// The scale Windows itself uses: -100 dBm is 0 %, -50 dBm is 100 %.
fn signal_percent(dbm: i32) -> u8 {
    (2 * (dbm.clamp(-100, -50) + 100)) as u8
}

/// Network names are bytes; nearly all are UTF-8 text.
fn network_name(bytes: &[u8]) -> Option<String> {
    let name = String::from_utf8_lossy(bytes);
    let name = name.trim_end_matches('\0');
    (!name.is_empty()).then(|| name.to_string())
}

#[derive(Debug, Clone, PartialEq)]
struct Adapter {
    /// As in `{4D36E972-...}`, with or without the braces.
    id: String,
    ethernet: bool,
    has_gateway: bool,
    metric: u32,
    ip: Option<IpAddr>,
}

fn address_of(adapters: &[Adapter], id: &str) -> Option<IpAddr> {
    let plain = |id: &str| id.trim_matches(['{', '}']).to_ascii_uppercase();
    adapters.iter().find(|a| plain(&a.id) == plain(id)).and_then(|a| a.ip)
}

/// The wired network that Windows prefers. Virtual switches and VPNs have no gateway or are not
/// Ethernet, and link-local addresses mean that no router answered.
fn wired_address(adapters: &[Adapter]) -> Option<IpAddr> {
    let usable = |ip: &IpAddr| !matches!(ip, IpAddr::V4(v4) if v4.is_link_local());
    adapters
        .iter()
        .filter(|a| a.ethernet && a.has_gateway && a.ip.as_ref().is_some_and(usable))
        .min_by_key(|a| a.metric)
        .and_then(|a| a.ip)
}

#[cfg(windows)]
mod native {
    use super::*;
    use crate::com::{on_thread, registry_text};
    use std::ffi::c_void;
    use std::net::Ipv4Addr;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, OnceLock, PoisonError};
    use std::time::Duration;
    use windows::core::{h, s, w, GUID, PCSTR};
    use windows::Networking::Connectivity::{ConnectionProfile, NetworkInformation};
    use windows::Security::Authorization::AppCapabilityAccess::{AppCapability, AppCapabilityAccessStatus};
    use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_BUFFER_OVERFLOW, HANDLE};
    use windows::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
        GAA_FLAG_SKIP_MULTICAST, IF_TYPE_ETHERNET_CSMACD, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows::Win32::NetworkManagement::WiFi::{
        dot11_BSS_type_any, wlan_interface_state_connected, wlan_intf_opcode_current_connection, wlan_intf_opcode_rssi,
        DOT11_BSS_TYPE, WLAN_BSS_LIST, WLAN_CONNECTION_ATTRIBUTES, WLAN_INTERFACE_INFO_LIST, WLAN_INTF_OPCODE, WLAN_RATE_SET,
    };
    use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, REG_ROUTINE_FLAGS};

    const LIMIT: Duration = Duration::from_millis(1500);
    /// From this build on (first previews of Windows 11 24H2) the Wi-Fi functions that reveal where
    /// the computer is need location access, and the first refusal makes Windows ask the user.
    const GUARDED_BUILD: u32 = 25976;

    pub async fn query() -> HostWifi {
        // A hanging Wi-Fi service must not collect one more thread at every refresh.
        static RUNNING: AtomicUsize = AtomicUsize::new(0);
        if RUNNING.fetch_add(1, Ordering::Relaxed) >= 4 {
            RUNNING.fetch_sub(1, Ordering::Relaxed);
            return HostWifi::default();
        }
        let known = Arc::new(Known::default());
        let found = known.clone();
        let started = on_thread("wifi", move || {
            look(&found);
            RUNNING.fetch_sub(1, Ordering::Relaxed);
        });
        match started {
            Ok(done) => _ = tokio::time::timeout(LIMIT, done).await,
            Err(_) => _ = RUNNING.fetch_sub(1, Ordering::Relaxed),
        }
        let mut answer = HostWifi::default();
        known.update(|w| answer = w.clone());
        answer
    }

    #[derive(Default)]
    struct Known(Mutex<HostWifi>);

    impl Known {
        fn update(&self, change: impl FnOnce(&mut HostWifi)) {
            change(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner));
        }
    }

    /// Writes down each fact as soon as it is known, for the case that time runs out.
    fn look(known: &Known) {
        let adapters = adapters();
        let Some(wlan) = Api::get().and_then(Wlan::open) else {
            return known.update(|w| w.link.ip = wired_address(&adapters));
        };
        let Some(interface) = wlan.connected() else {
            return known.update(|w| w.link.ip = wired_address(&adapters));
        };
        let ip = address_of(&adapters, &format!("{interface:?}"));
        known.update(|w| w.link.ip = ip);

        // Needs no permission, but only exists since Windows 11 24H2.
        let quality = wlan.quality(&interface);
        known.update(|w| {
            w.link.signal = quality.as_ref().map(|q| q.signal);
            w.link.band = quality.as_ref().and_then(|q| band(q.mhz)).map(String::from);
        });

        let refused = || {
            let signal = quality.as_ref().map(|q| q.signal).or_else(|| wlan.rssi(&interface).map(signal_percent));
            known.update(|w| {
                w.link.signal = signal;
                w.needs_permission = true;
            });
        };
        if location_is_guarded() {
            // The way to the name that Microsoft recommends. It also avoids the location symbol
            // that the functions below put into the notification area.
            if let Some(name) = profile_name(&interface) {
                return known.update(|w| w.link.ssid = Some(name));
            }
            if !location_is_allowed() {
                return refused();
            }
        }
        match wlan.connection(&interface) {
            Ok(connection) => {
                let mhz = if quality.is_none() { wlan.frequency(&interface, connection.bssid) } else { None };
                known.update(|w| {
                    w.link.ssid = network_name(&connection.ssid);
                    w.link.signal = Some(connection.signal);
                    if let Some(name) = mhz.and_then(band) {
                        w.link.band = Some(name.into());
                    }
                });
            }
            Err(code) if code == ERROR_ACCESS_DENIED.0 => refused(),
            Err(code) => tracing::debug!("no details about the Wi-Fi connection: error {code}"),
        }
    }

    fn location_is_guarded() -> bool {
        let build = registry_text(
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows NT\CurrentVersion",
            Some("CurrentBuildNumber"),
            REG_ROUTINE_FLAGS(0),
        );
        // When in doubt, do not risk a question on the screen.
        build.and_then(|b| b.parse().ok()).is_none_or(|build: u32| build >= GUARDED_BUILD)
    }

    // The two functions below leave the start of COM to the `windows` crate. It caches the factories
    // of the classes for good, and also keeps COM running for good; an apartment that ended with
    // this thread could unload the libraries that the cache points to.

    /// Looks without asking. Anything but a clear yes could put a question on the screen.
    fn location_is_allowed() -> bool {
        let access = AppCapability::Create(h!("wiFiControl")).and_then(|c| c.CheckAccess());
        access.is_ok_and(|a| a == AppCapabilityAccessStatus::Allowed)
    }

    fn profile_name(interface: &GUID) -> Option<String> {
        let name = |profile: ConnectionProfile| -> Option<String> {
            let wifi =
                profile.IsWlanConnectionProfile().ok()? && profile.NetworkAdapter().ok()?.NetworkAdapterId().ok()? == *interface;
            let name = wifi.then(|| profile.WlanConnectionProfileDetails().ok()?.GetConnectedSsid().ok()).flatten()?;
            (!name.is_empty()).then(|| name.to_string())
        };
        // The list may contain every network this computer has ever been on.
        NetworkInformation::GetInternetConnectionProfile().ok().and_then(name).or_else(|| {
            let profiles = NetworkInformation::GetConnectionProfiles().ok()?;
            profiles.into_iter().find_map(name)
        })
    }

    // ---------------------------------------------------------------- wlanapi ---

    type Open = unsafe extern "system" fn(u32, *const c_void, *mut u32, *mut HANDLE) -> u32;
    type Close = unsafe extern "system" fn(HANDLE, *const c_void) -> u32;
    type Free = unsafe extern "system" fn(*const c_void);
    type EnumInterfaces = unsafe extern "system" fn(HANDLE, *const c_void, *mut *mut WLAN_INTERFACE_INFO_LIST) -> u32;
    type QueryInterface = unsafe extern "system" fn(
        HANDLE,
        *const GUID,
        WLAN_INTF_OPCODE,
        *const c_void,
        *mut u32,
        *mut *mut c_void,
        *mut c_void,
    ) -> u32;
    type GetBssList = unsafe extern "system" fn(
        HANDLE,
        *const GUID,
        *const c_void,
        DOT11_BSS_TYPE,
        i32,
        *const c_void,
        *mut *mut WLAN_BSS_LIST,
    ) -> u32;

    /// Loaded on demand: editions of Windows without Wi-Fi support do not have this library, and
    /// the program would not start there if it were linked.
    struct Api {
        open: Open,
        close: Close,
        free: Free,
        enum_interfaces: EnumInterfaces,
        query_interface: QueryInterface,
        get_bss_list: GetBssList,
    }

    impl Api {
        fn get() -> Option<&'static Self> {
            static API: OnceLock<Option<Api>> = OnceLock::new();
            API.get_or_init(|| Self::load().ok()).as_ref()
        }

        fn load() -> windows::core::Result<Self> {
            // SAFETY: a system library that is never unloaded, so the functions stay valid. The
            // types above repeat the declarations in wlanapi.h.
            unsafe {
                let library = LoadLibraryExW(w!("wlanapi.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
                let find = |name: PCSTR| GetProcAddress(library, name).ok_or_else(windows::core::Error::from_thread);
                Ok(Self {
                    open: std::mem::transmute::<unsafe extern "system" fn() -> isize, Open>(find(s!("WlanOpenHandle"))?),
                    close: std::mem::transmute::<unsafe extern "system" fn() -> isize, Close>(find(s!("WlanCloseHandle"))?),
                    free: std::mem::transmute::<unsafe extern "system" fn() -> isize, Free>(find(s!("WlanFreeMemory"))?),
                    enum_interfaces: std::mem::transmute::<unsafe extern "system" fn() -> isize, EnumInterfaces>(find(s!(
                        "WlanEnumInterfaces"
                    ))?),
                    query_interface: std::mem::transmute::<unsafe extern "system" fn() -> isize, QueryInterface>(find(s!(
                        "WlanQueryInterface"
                    ))?),
                    get_bss_list: std::mem::transmute::<unsafe extern "system" fn() -> isize, GetBssList>(find(s!(
                        "WlanGetNetworkBssList"
                    ))?),
                })
            }
        }
    }

    struct Wlan {
        api: &'static Api,
        handle: HANDLE,
    }

    impl Drop for Wlan {
        fn drop(&mut self) {
            // SAFETY: the handle came from WlanOpenHandle.
            unsafe { (self.api.close)(self.handle, std::ptr::null()) };
        }
    }

    /// A block that wlanapi allocated.
    struct Block<T> {
        api: &'static Api,
        data: *mut T,
        /// Zero when the function does not tell.
        size: usize,
    }

    impl<T> Drop for Block<T> {
        fn drop(&mut self) {
            // SAFETY: allocated by wlanapi and freed once.
            unsafe { (self.api.free)(self.data.cast()) };
        }
    }

    struct Connection {
        ssid: Vec<u8>,
        bssid: [u8; 6],
        signal: u8,
    }

    struct Quality {
        signal: u8,
        mhz: u32,
    }

    /// WLAN_REALTIME_CONNECTION_QUALITY, not in the `windows` crate yet.
    const REALTIME_QUALITY: WLAN_INTF_OPCODE = WLAN_INTF_OPCODE(19);

    #[repr(C)]
    struct RealtimeQuality {
        phy_type: i32,
        link_quality: u32,
        rx_rate: u32,
        tx_rate: u32,
        multi_link: i32,
        link_count: u32,
        links: [RealtimeLink; 1],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct RealtimeLink {
        id: u8,
        center_mhz: u32,
        bandwidth: u32,
        rssi: i32,
        rates: WLAN_RATE_SET,
    }

    impl Wlan {
        /// None when the Wi-Fi service does not run.
        fn open(api: &'static Api) -> Option<Self> {
            let (mut version, mut handle) = (0, HANDLE::default());
            // SAFETY: writes the two values. 2 is the API of Windows Vista and later.
            let status = unsafe { (api.open)(2, std::ptr::null(), &mut version, &mut handle) };
            (status == 0).then_some(Self { api, handle })
        }

        fn connected(&self) -> Option<GUID> {
            let mut data = std::ptr::null_mut();
            // SAFETY: on success `data` is a list that we have to free; the array at its end has as
            // many elements as the list says.
            unsafe {
                if (self.api.enum_interfaces)(self.handle, std::ptr::null(), &mut data) != 0 || data.is_null() {
                    return None;
                }
                let list = Block { api: self.api, data, size: 0 };
                let first = (&raw const (*list.data).InterfaceInfo)
                    .cast::<windows::Win32::NetworkManagement::WiFi::WLAN_INTERFACE_INFO>();
                (0..(*list.data).dwNumberOfItems as usize)
                    .map(|i| first.add(i))
                    .find(|i| (**i).isState == wlan_interface_state_connected)
                    .map(|i| (*i).InterfaceGuid)
            }
        }

        fn query<T>(&self, interface: &GUID, what: WLAN_INTF_OPCODE) -> Result<Block<T>, u32> {
            let (mut size, mut data) = (0, std::ptr::null_mut());
            // SAFETY: on success `data` is a block of `size` bytes that we have to free.
            let status = unsafe {
                (self.api.query_interface)(
                    self.handle,
                    interface,
                    what,
                    std::ptr::null(),
                    &mut size,
                    &mut data,
                    std::ptr::null_mut(),
                )
            };
            if status != 0 || data.is_null() {
                return Err(status);
            }
            let block = Block { api: self.api, data: data.cast::<T>(), size: size as usize };
            if block.size < size_of::<T>() {
                return Err(u32::MAX);
            }
            Ok(block)
        }

        /// Reveals the location: only with `location_is_allowed`, or before it was guarded.
        fn connection(&self, interface: &GUID) -> Result<Connection, u32> {
            let block = self.query::<WLAN_CONNECTION_ATTRIBUTES>(interface, wlan_intf_opcode_current_connection)?;
            // SAFETY: `query` checked the size. Only plain numbers are read.
            let link = unsafe { (*block.data).wlanAssociationAttributes };
            let length = (link.dot11Ssid.uSSIDLength as usize).min(link.dot11Ssid.ucSSID.len());
            Ok(Connection {
                ssid: link.dot11Ssid.ucSSID[..length].to_vec(),
                bssid: link.dot11Bssid,
                signal: link.wlanSignalQuality.min(100) as u8,
            })
        }

        /// Reveals the location: only with `location_is_allowed`, or before it was guarded.
        fn frequency(&self, interface: &GUID, bssid: [u8; 6]) -> Option<u32> {
            let mut data = std::ptr::null_mut();
            // SAFETY: as in `connected`. Fields are read one by one, because the list may contain a
            // truth value that is not a valid `bool`.
            unsafe {
                let status = (self.api.get_bss_list)(
                    self.handle,
                    interface,
                    std::ptr::null(),
                    dot11_BSS_type_any,
                    0,
                    std::ptr::null(),
                    &mut data,
                );
                if status != 0 || data.is_null() {
                    return None;
                }
                let list = Block { api: self.api, data, size: 0 };
                let first =
                    (&raw const (*list.data).wlanBssEntries).cast::<windows::Win32::NetworkManagement::WiFi::WLAN_BSS_ENTRY>();
                (0..(*list.data).dwNumberOfItems as usize)
                    .map(|i| first.add(i))
                    .find(|e| (**e).dot11Bssid == bssid)
                    .map(|e| (*e).ulChCenterFrequency / 1000)
            }
        }

        fn quality(&self, interface: &GUID) -> Option<Quality> {
            let block = self.query::<RealtimeQuality>(interface, REALTIME_QUALITY).ok()?;
            // SAFETY: the block holds the structure, and `count` is limited to what fits into it.
            unsafe {
                let first = (&raw const (*block.data).links).cast::<RealtimeLink>();
                let room = (block.size - std::mem::offset_of!(RealtimeQuality, links)) / size_of::<RealtimeLink>();
                let count = ((*block.data).link_count as usize).min(room);
                let best = (0..count).map(|i| *first.add(i)).max_by_key(|l| l.rssi)?;
                Some(Quality { signal: (*block.data).link_quality.min(100) as u8, mhz: best.center_mhz })
            }
        }

        fn rssi(&self, interface: &GUID) -> Option<i32> {
            let block = self.query::<i32>(interface, wlan_intf_opcode_rssi).ok()?;
            // SAFETY: `query` checked the size.
            Some(unsafe { *block.data })
        }
    }

    // --------------------------------------------------------------- adapters ---

    /// Those that are connected, with their first IPv4 address.
    fn adapters() -> Vec<Adapter> {
        let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER | GAA_FLAG_INCLUDE_GATEWAYS;
        let mut size = 16 << 10;
        for _ in 0..3 {
            // u64 for the alignment that the structures need.
            let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
            let first = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
            // SAFETY: `size` is not larger than the buffer; it returns the size that is needed.
            match unsafe { GetAdaptersAddresses(AF_INET.0.into(), flags, None, Some(first), &mut size) } {
                // SAFETY: a linked list inside `buffer`.
                0 => return unsafe { read_adapters(first) },
                code if code == ERROR_BUFFER_OVERFLOW.0 => size += 4 << 10,
                _ => break,
            }
        }
        Vec::new()
    }

    /// # Safety
    /// `next` is null or the head of a list that GetAdaptersAddresses has filled in for AF_INET.
    unsafe fn read_adapters(mut next: *const IP_ADAPTER_ADDRESSES_LH) -> Vec<Adapter> {
        let mut found = Vec::new();
        // SAFETY: the caller vouches for the list; all pointers in it are null or valid.
        while let Some(adapter) = unsafe { next.as_ref() } {
            next = adapter.Next;
            if adapter.OperStatus != IfOperStatusUp {
                continue;
            }
            // SAFETY: as above. Only IPv4 was asked for, so every address is a SOCKADDR_IN.
            unsafe {
                let ip = adapter.FirstUnicastAddress.as_ref().and_then(|a| {
                    let address = a.Address.lpSockaddr.cast::<SOCKADDR_IN>().as_ref()?;
                    (address.sin_family == AF_INET)
                        .then(|| IpAddr::from(Ipv4Addr::from(address.sin_addr.S_un.S_addr.to_ne_bytes())))
                });
                found.push(Adapter {
                    id: adapter.AdapterName.to_string().unwrap_or_default(),
                    ethernet: adapter.IfType == IF_TYPE_ETHERNET_CSMACD,
                    has_gateway: !adapter.FirstGatewayAddress.is_null(),
                    metric: adapter.Ipv4Metric,
                    ip,
                });
            }
        }
        found
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::time::Instant;

        #[test]
        fn structures_match_the_header() {
            // As laid out by a C compiler: the byte is followed by three of padding.
            assert_eq!(std::mem::offset_of!(RealtimeQuality, links), 24);
            assert_eq!(std::mem::offset_of!(RealtimeLink, center_mhz), 4);
            assert_eq!(std::mem::offset_of!(RealtimeLink, rssi), 12);
        }

        #[test]
        #[ignore = "needs Windows; run by the Windows CI job"]
        fn answers_in_time_with_or_without_wifi() {
            let begun = Instant::now();
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            let known = runtime.block_on(query());
            // Repeated calls, each on a thread of its own, share what is cached.
            assert_eq!(runtime.block_on(query()).link.ip, known.link.ip);
            assert!(begun.elapsed() < 2 * LIMIT + Duration::from_millis(300), "{:?}", begun.elapsed());
            println!("{known:?} after {:?}", begun.elapsed());
            println!("location: guarded {}, allowed {}", location_is_guarded(), location_is_allowed());
            let adapters = adapters();
            println!("{adapters:?}");
            assert!(!adapters.is_empty());
            if known.link.ssid.is_none() && known.link.signal.is_none() {
                assert_eq!(known.link.ip, wired_address(&adapters));
                assert_eq!(known.link.band, None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frequencies_belong_to_a_band() {
        for (mhz, expected) in [
            (2412, Some("2.4 GHz")),
            (2484, Some("2.4 GHz")),
            (5180, Some("5 GHz")),
            (5885, Some("5 GHz")),
            (5955, Some("6 GHz")),
            (7115, Some("6 GHz")),
            (0, None),
            (60480, None),
        ] {
            assert_eq!(band(mhz), expected, "{mhz}");
        }
    }

    #[test]
    fn signal_and_name() {
        assert_eq!([-120, -100, -75, -50, 0].map(signal_percent), [0, 0, 50, 100, 100]);
        assert_eq!(network_name("我家 Wi-Fi".as_bytes()).as_deref(), Some("我家 Wi-Fi"));
        assert_eq!(network_name(b""), None);
        assert_eq!(network_name(&[0; 8]), None);
    }

    #[test]
    fn finds_the_right_address() {
        let adapter = |id: &str, ethernet, has_gateway, metric, ip: [u8; 4]| Adapter {
            id: id.into(),
            ethernet,
            has_gateway,
            metric,
            ip: Some(ip.into()),
        };
        let all = [
            adapter("{AA-01}", true, false, 5, [172, 20, 0, 1]),
            adapter("{AA-02}", true, true, 25, [192, 168, 1, 7]),
            adapter("{AA-03}", true, true, 15, [10, 0, 0, 7]),
            adapter("{AA-04}", true, true, 1, [169, 254, 3, 3]),
            adapter("{AA-05}", false, true, 2, [192, 168, 1, 8]),
        ];
        assert_eq!(wired_address(&all), Some([10, 0, 0, 7].into()));
        assert_eq!(wired_address(&all[..1]), None);
        assert_eq!(address_of(&all, "aa-05"), Some([192, 168, 1, 8].into()));
        assert_eq!(address_of(&all, "aa-99"), None);
    }
}
