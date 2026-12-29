//! The Bluetooth device list shown inside the island: paired devices, which
//! are connected, and connect/disconnect for headphones and speakers.
//!
//! The list comes from Windows' own record of paired devices (the classic
//! Bluetooth calls): its device search can take half a minute after
//! Bluetooth is turned on, and was often late to say a device connected.
//!
//! Windows has no public "connect this paired device" call. For audio
//! devices the Bluetooth audio driver takes a one-shot reconnect or
//! disconnect request on its kernel-streaming filter, which is what this
//! uses; other devices (mice, keyboards) connect by themselves when used.

use super::batteries::{Device, Kind};
use windows::Devices::Bluetooth::{BluetoothConnectionStatus, BluetoothLEDevice};
use windows::Devices::Enumeration::{DeviceInformation, DeviceInformationKind};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_Interface_List_SizeW, CM_Get_Device_Interface_ListW, CR_SUCCESS,
};
use windows::Win32::Devices::Bluetooth::{
    BLUETOOTH_DEVICE_INFO, BLUETOOTH_DEVICE_SEARCH_PARAMS, BluetoothFindDeviceClose, BluetoothFindFirstDevice, BluetoothFindNextDevice,
};
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
use windows::Win32::System::IO::DeviceIoControl;
use windows::core::{GUID, HSTRING, PCWSTR};

#[derive(Clone, Debug, PartialEq)]
pub struct BtDevice {
    /// "00:11:22:aa:bb:cc".
    pub address: String,
    pub name: String,
    pub connected: bool,
    /// Headphones or a speaker: these can be connected from the list.
    pub audio: bool,
}

/// Whether a kernel-streaming filter path belongs to the Bluetooth device
/// with `address` (paths carry the address as 12 hex digits).
pub fn address_in_path(address: &str, path: &str) -> bool {
    let hex: String = address.chars().filter(|c| c.is_ascii_hexdigit()).collect::<String>().to_ascii_lowercase();
    let path = path.to_ascii_lowercase();
    hex.len() == 12 && (path.contains("bthenum") || path.contains("bthhfenum") || path.contains("bthle")) && path.contains(&hex)
}

const KSCATEGORY_AUDIO: GUID = GUID::from_u128(0x6994ad04_93ef_11d0_a3cc_00a0c9223196);
const KSPROPSETID_BT_AUDIO: GUID = GUID::from_u128(0x7fa06c40_b8f6_4c7e_8556_e8c33a12e54d);
const ONESHOT_RECONNECT: u32 = 0;
const ONESHOT_DISCONNECT: u32 = 1;
const KSPROPERTY_TYPE_GET: u32 = 1;
const IOCTL_KS_PROPERTY: u32 = 0x002F_0003;

#[repr(C)]
struct KsProperty {
    set: GUID,
    id: u32,
    flags: u32,
}

/// Kernel-streaming audio filter paths (headphones and speakers among them).
fn audio_filters() -> Vec<String> {
    unsafe {
        let mut len = 0u32;
        if CM_Get_Device_Interface_List_SizeW(&mut len, &KSCATEGORY_AUDIO, PCWSTR::null(), CM_GET_DEVICE_INTERFACE_LIST_PRESENT) != CR_SUCCESS {
            return Vec::new();
        }
        let mut buf = vec![0u16; len as usize];
        if CM_Get_Device_Interface_ListW(&KSCATEGORY_AUDIO, PCWSTR::null(), &mut buf, CM_GET_DEVICE_INTERFACE_LIST_PRESENT) != CR_SUCCESS {
            return Vec::new();
        }
        buf.split(|c| *c == 0).filter(|s| !s.is_empty()).map(String::from_utf16_lossy).collect()
    }
}

/// Headphones or a speaker.
pub fn is_audio(address: &str) -> bool {
    audio_filters().iter().any(|f| address_in_path(address, f))
}

/// The device's address at the end of a Bluetooth device id
/// ("Bluetooth#Bluetooth<this PC>-<the device>").
pub fn address_of_id(id: &str) -> Option<&str> {
    let (_, a) = id.rsplit_once('-')?;
    (a.len() == 17 && a.chars().all(|c| c.is_ascii_hexdigit() || c == ':')).then_some(a)
}

/// Association endpoints (paired or nearby devices) matching `aqs`, with
/// the extra `props` read.
pub fn aep_find(aqs: &str, props: &[&str]) -> Vec<DeviceInformation> {
    let props: Vec<HSTRING> = props.iter().map(|p| HSTRING::from(*p)).collect();
    let props = windows::Foundation::Collections::IIterable::<HSTRING>::from(props);
    DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(&HSTRING::from(aqs), &props, DeviceInformationKind::AssociationEndpoint)
        .and_then(|op| op.join())
        .map(|v| v.into_iter().collect())
        .unwrap_or_default()
}

/// "a1:b2:c3:d4:e5:f6" for a device address as Windows keeps it.
fn address_text(raw: u64) -> String {
    (0..6).rev().map(|i| format!("{:02x}", (raw >> (8 * i)) & 0xFF)).collect::<Vec<_>>().join(":")
}

fn name_text(raw: &[u16]) -> String {
    let end = raw.iter().position(|c| *c == 0).unwrap_or(raw.len());
    String::from_utf16_lossy(&raw[..end])
}

/// (address, name, connected, class) of each paired device, from Windows' record:
/// no search, so it answers at once.
fn paired() -> Vec<(String, String, bool, u32)> {
    let params = BLUETOOTH_DEVICE_SEARCH_PARAMS {
        dwSize: size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
        fReturnAuthenticated: true.into(),
        fReturnRemembered: true.into(),
        fReturnUnknown: false.into(),
        fReturnConnected: true.into(),
        fIssueInquiry: false.into(),
        cTimeoutMultiplier: 0,
        hRadio: HANDLE::default(),
    };
    let fresh = || BLUETOOTH_DEVICE_INFO { dwSize: size_of::<BLUETOOTH_DEVICE_INFO>() as u32, ..Default::default() };
    let mut info = fresh();
    let mut out: Vec<(String, String, bool, u32)> = Vec::new();
    unsafe {
        // None paired, or no Bluetooth at all.
        let Ok(find) = BluetoothFindFirstDevice(&params, &mut info) else { return out };
        loop {
            if info.fRemembered.as_bool() || info.fAuthenticated.as_bool() {
                let address = address_text(info.Address.Anonymous.ullLong);
                if !out.iter().any(|d| d.0 == address) {
                    out.push((address, name_text(&info.szName), info.fConnected.as_bool(), info.ulClassofDevice));
                }
            }
            info = fresh();
            if BluetoothFindNextDevice(find, &mut info).is_err() {
                break;
            }
        }
        let _ = BluetoothFindDeviceClose(find);
    }
    out
}

/// The connected paired device the tile names (address, name), from
/// Windows' record: it answers at once.
pub fn connected() -> Option<(String, String)> {
    pick_connected(&devices()).map(|d| (d.address.clone(), d.name.clone()))
}

/// Headphones or a speaker before a mouse or keyboard: theirs is the
/// battery worth showing.
pub fn pick_connected(list: &[BtDevice]) -> Option<&BtDevice> {
    let on = || list.iter().filter(|d| d.connected);
    on().find(|d| d.audio).or_else(|| on().next())
}

/// Windows' device property for the battery a hands-free device reports.
const BATTERY_KEY: &str = "{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2";

/// The battery a connected device reports to Windows (earbuds and headsets
/// often do, through hands-free); None when it doesn't. A device search:
/// slow, so not on the controls' own thread.
pub fn battery_of(address: &str) -> Option<u8> {
    reported().into_iter().find(|(id, n)| *n <= 100 && address_in_path(address, id)).map(|(_, n)| n)
}

/// Phones and computers, by a classic device's class.
fn is_phone_or_pc(class: u32) -> bool {
    matches!((class >> 8) & 0x1F, 1 | 2)
}

/// Whether an LE link is only the quiet one a phone or computer keeps up by
/// itself (Phone Link, Dynamic lock): Windows can hold it for hours while
/// the device isn't connected in anyone's eyes, and nothing here ends it.
/// `looks`: what it says it looks like, 0 when that isn't known.
fn is_background(address: &str, name: &str, looks: u16, paired: &[(String, String, bool, u32)]) -> bool {
    matches!(looks >> 6, 1 | 2) || paired.iter().any(|(a, n, _, class)| is_phone_or_pc(*class) && (a.eq_ignore_ascii_case(address) || n == name))
}

/// The same for an LE device that has just come.
pub fn comes_quietly(id: &str, name: &str) -> bool {
    id.starts_with("BluetoothLE#") && is_background(address_of_id(id).unwrap_or(""), name, 0, &paired())
}

/// Every connected device, classic and LE, each address once.
pub fn connected_devices() -> Vec<Device> {
    let all = paired();
    let mut on: Vec<Device> = all
        .clone()
        .into_iter()
        .filter(|d| d.2)
        .map(|(address, name, _, class)| Device { address, name, kind: Kind::of_class(class), percent: None })
        .collect();
    const LOOKS_LIKE: &str = "System.Devices.Aep.Bluetooth.Le.Appearance";
    let le = BluetoothLEDevice::GetDeviceSelectorFromConnectionStatus(BluetoothConnectionStatus::Connected);
    for d in le.map(|aqs| aep_find(&aqs.to_string_lossy(), &[LOOKS_LIKE])).unwrap_or_default() {
        let id = d.Id().map(|i| i.to_string_lossy()).unwrap_or_default();
        let Some(address) = address_of_id(&id).map(str::to_ascii_lowercase) else { continue };
        let name = d.Name().map(|n| n.to_string_lossy()).unwrap_or_default();
        if name.is_empty() || on.iter().any(|o| o.address == address) {
            continue;
        }
        let looks = d.Properties().and_then(|p| p.Lookup(&HSTRING::from(LOOKS_LIKE))).ok();
        let looks = looks.and_then(|v| windows::core::Interface::cast::<windows::Foundation::IPropertyValue>(&v).ok()?.GetUInt16().ok());
        let looks = looks.unwrap_or(0);
        if is_background(&address, &name, looks, &all) {
            continue;
        }
        on.push(Device { address, name, kind: Kind::of_appearance(looks), percent: None });
    }
    on
}

/// Every battery Windows holds for a Bluetooth device, with the id of the
/// node it is on (the device's own, or its hands-free one): also old ones of
/// devices that are away.
pub fn reported() -> Vec<(String, u8)> {
    let props = windows::Foundation::Collections::IIterable::<HSTRING>::from(vec![HSTRING::from(BATTERY_KEY)]);
    let found = DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(
        &HSTRING::from("System.Devices.DeviceInstanceId:~<\"BTH\""),
        &props,
        DeviceInformationKind::Device,
    )
    .and_then(|op| op.join());
    found.map(|all| all.into_iter().collect::<Vec<_>>()).unwrap_or_default().into_iter().filter_map(|d| {
        let v = d.Properties().ok()?.Lookup(&HSTRING::from(BATTERY_KEY)).ok()?;
        let n = windows::core::Interface::cast::<windows::Foundation::IPropertyValue>(&v).ok()?.GetUInt8().ok()?;
        Some((d.Id().ok()?.to_string_lossy(), n))
    })
    .collect()
}

/// What the Bluetooth tile says: the connected device and its battery, or
/// just "Bluetooth".
pub fn tile_label(on: Option<bool>, device: Option<&(String, Option<u8>)>, plain: &str) -> String {
    match device.filter(|_| on == Some(true)) {
        Some((name, Some(pct))) if !name.is_empty() => format!("{name} \u{00B7} {pct}%"),
        Some((name, None)) if !name.is_empty() => name.clone(),
        _ => plain.to_string(),
    }
}

/// Paired classic Bluetooth devices, connected first.
pub fn devices() -> Vec<BtDevice> {
    let filters = audio_filters();
    let mut list: Vec<BtDevice> = paired()
        .into_iter()
        .map(|(address, name, connected, _)| BtDevice { audio: filters.iter().any(|f| address_in_path(&address, f)), connected, address, name })
        .collect();
    list.sort_by(|a, b| b.connected.cmp(&a.connected).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    list
}

/// Connects or disconnects a paired headphone or speaker.
pub fn set_connected(address: &str, on: bool) -> Result<(), String> {
    crate::support::changes_this_pc("bluetooth set connected");
    let prop = KsProperty { set: KSPROPSETID_BT_AUDIO, id: if on { ONESHOT_RECONNECT } else { ONESHOT_DISCONNECT }, flags: KSPROPERTY_TYPE_GET };
    let mut any = false;
    for path in audio_filters().iter().filter(|p| address_in_path(address, p)) {
        unsafe {
            let Ok(h) = CreateFileW(&HSTRING::from(path.as_str()), (GENERIC_READ | GENERIC_WRITE).0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, None)
            else {
                continue;
            };
            let mut returned = 0u32;
            let ok = DeviceIoControl(h, IOCTL_KS_PROPERTY, Some((&prop as *const KsProperty).cast()), size_of::<KsProperty>() as u32, None, 0, Some(&mut returned), None);
            any |= ok.is_ok();
            let _ = CloseHandle(h);
        }
    }
    if any { Ok(()) } else { Err(k!("That device can only be connected from Windows' Bluetooth settings").into()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_paths_match_the_device_address() {
        let path = r"\\?\BTHENUM#{0000110b-0000-1000-8000-00805f9b34fb}_LOCALMFG&0002#7&2a1b&0&A1B2C3D4E5F6_C00000000#{6994ad04-93ef-11d0-a3cc-00a0c9223196}\whsbtsnk";
        assert!(address_in_path("a1:b2:c3:d4:e5:f6", path));
        assert!(!address_in_path("00:11:22:33:44:55", path));
        let usb = r"\\?\USB#VID_1234&PID_5678&MI_00#A1B2C3D4E5F6#{6994ad04-93ef-11d0-a3cc-00a0c9223196}\global";
        assert!(!address_in_path("a1:b2:c3:d4:e5:f6", usb));
    }

    #[test]
    fn a_phones_quiet_link_is_no_connection() {
        let (phone, buds, me) = ("a1:b2:c3:d4:e5:f6", "00:00:00:00:00:02", "00:00:00:00:00:03");
        let paired = [(phone.to_string(), "Phone".to_string(), false, 0x5A020C), (buds.into(), "Buds".into(), false, 0x240404), (me.into(), "PC".into(), true, 0x2A010C)];
        assert!(is_background(phone, "Phone", 0, &paired));
        assert!(is_background("11:22:33:44:55:66", "Phone", 0, &paired), "phones use another address there");
        assert!(is_background("A1:B2:C3:D4:E5:F6", "Renamed", 0, &paired) && is_background(me, "PC", 0, &paired));
        assert!(!is_background(buds, "Buds", 0, &paired), "LE Audio is a real connection");
        assert!(!is_background("11:22:33:44:55:66", "Mouse", 962, &paired));
        // Paired only that way: it says itself what it is.
        assert!(is_background("11:22:33:44:55:66", "Other phone", 64, &[]) && !is_background("11:22:33:44:55:66", "Mouse", 962, &[]));
    }

    /// Counts only.
    #[test]
    #[ignore = "reads this PC's Bluetooth"]
    fn live_quiet_links_are_left_out() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let le = BluetoothLEDevice::GetDeviceSelectorFromConnectionStatus(BluetoothConnectionStatus::Connected).unwrap();
        let ids: Vec<_> = aep_find(&le.to_string_lossy(), &[]).iter().map(|d| (d.Id().unwrap().to_string_lossy(), d.Name().unwrap().to_string_lossy())).collect();
        let le = BluetoothLEDevice::GetDeviceSelectorFromPairingState(true).unwrap();
        for d in aep_find(&le.to_string_lossy(), &[]) {
            let (id, name) = (d.Id().unwrap().to_string_lossy(), d.Name().unwrap().to_string_lossy());
            println!("paired LE device, named as a paired classic one: {}, quiet: {}", paired().iter().any(|p| p.1 == name), comes_quietly(&id, &name));
        }
        println!("LE links: {}, quiet: {}, said to be connected: {}", ids.len(), ids.iter().filter(|(i, n)| comes_quietly(i, n)).count(), connected_devices().len());
    }

    #[test]
    fn a_device_id_ends_with_its_address() {
        assert_eq!(address_of_id("Bluetooth#Bluetooth00:11:22:33:44:55-a1:b2:c3:d4:e5:f6"), Some("a1:b2:c3:d4:e5:f6"));
        assert_eq!(address_of_id("BluetoothLE#Bluetooth00:11:22:33:44:55-something"), None);
        assert_eq!(address_of_id(""), None);
    }

    #[test]
    fn a_device_address_reads_as_text_that_finds_its_filters() {
        let a = address_text(0xA1B2_C3D4_E5F6);
        assert_eq!(a, "a1:b2:c3:d4:e5:f6");
        let path = r"\\?\BTHENUM#{0000110b-0000-1000-8000-00805f9b34fb}_LOCALMFG&0002#7&2a1b&0&A1B2C3D4E5F6_C00000000#{6994ad04-93ef-11d0-a3cc-00a0c9223196}\whsbtsnk";
        assert!(address_in_path(&a, path));
        assert_eq!(address_text(0x0000_0000_0A0B), "00:00:00:00:0a:0b");
    }

    #[test]
    #[ignore = "reads this PC's Bluetooth"]
    fn live_connected_device_battery() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let at = std::time::Instant::now();
        let dev = connected();
        // Yes/no only: names are the user's.
        let battery = dev.as_ref().and_then(|(a, _)| battery_of(a));
        println!("connected: {}, battery known: {}, {} ms", dev.is_some(), battery.is_some(), at.elapsed().as_millis());
    }

    #[test]
    fn the_tile_prefers_connected_headphones_to_a_mouse() {
        let dev = |name: &str, connected, audio| BtDevice { address: String::new(), name: name.into(), connected, audio };
        let list = [dev("Mouse", true, false), dev("Buds", true, true), dev("Speaker", false, true)];
        assert_eq!(pick_connected(&list).map(|d| d.name.as_str()), Some("Buds"));
        assert_eq!(pick_connected(&list[..1]).map(|d| d.name.as_str()), Some("Mouse"));
        assert_eq!(pick_connected(&list[2..]), None);
    }

    #[test]
    fn the_tile_names_the_connected_device_and_its_battery() {
        let buds = ("Buds".to_string(), Some(80));
        assert_eq!(tile_label(Some(true), Some(&buds), "Bluetooth"), "Buds \u{00B7} 80%");
        assert_eq!(tile_label(Some(true), Some(&("Buds".to_string(), None)), "Bluetooth"), "Buds");
        assert_eq!(tile_label(Some(true), None, "Bluetooth"), "Bluetooth");
        assert_eq!(tile_label(Some(false), Some(&buds), "Bluetooth"), "Bluetooth", "off: nothing is connected");
        assert_eq!(tile_label(Some(true), Some(&(String::new(), None)), "Bluetooth"), "Bluetooth");
    }

    #[test]
    fn a_name_ends_at_its_first_nul() {
        let mut raw = [0u16; 248];
        for (i, c) in "Buds".encode_utf16().enumerate() {
            raw[i] = c;
        }
        assert_eq!(name_text(&raw), "Buds");
        assert_eq!(name_text(&[0u16; 4]), "");
    }

    /// Counts only: the devices' names are the user's.
    #[test]
    #[ignore = "reads this PC's paired devices"]
    fn live_paired_devices_are_listed() {
        let t = std::time::Instant::now();
        let list = devices();
        println!("paired: {}, connected: {}, audio: {}, took {} ms", list.len(), list.iter().filter(|d| d.connected).count(), list.iter().filter(|d| d.audio).count(), t.elapsed().as_millis());
        println!("Bluetooth on (Windows' switch): {:?}", super::super::radios::Radios::new().states().1);
    }

    /// As the app asks: on a thread of its own, from a UI thread, with the
    /// "just connected" watcher running. Counts only.
    #[test]
    #[ignore = "reads this PC's paired devices"]
    fn live_paired_devices_are_listed_as_the_app_asks() {
        let _queue = crate::ui_thread().unwrap();
        let (tx, _rx) = crate::events::EventSender::new(windows::Win32::Foundation::HWND::default());
        let _watch = crate::popups::sources::BluetoothWatch::new(tx).unwrap();
        for round in 0..3 {
            let (send, got) = std::sync::mpsc::channel();
            let t = std::time::Instant::now();
            crate::net::spawn("controls-list", move || {
                let _ = send.send(devices().len());
            });
            let n = got.recv_timeout(std::time::Duration::from_secs(20));
            println!("round {round}: {n:?} after {} ms", t.elapsed().as_millis());
        }
    }
}
