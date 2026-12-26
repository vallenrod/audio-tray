//! Core Audio: listing outputs, switching the default, change notifications.

use std::ffi::c_void;
use windows::core::{implement, interface, IUnknown, GUID, HRESULT, HSTRING, PCWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{HWND, LPARAM, PROPERTYKEY, WPARAM};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{
    CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, STGM_READ,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

type Result<T> = windows::core::Result<T>;

#[derive(Clone, Debug)]
pub struct Device {
    pub id: String,
    pub name: String,
    /// Plugged in and enabled, i.e. can be made the default.
    pub active: bool,
}

const POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

/// Windows has no public API for changing the default device. This interface is
/// undocumented, but it is what the Sound control panel uses and it has been
/// stable since Windows 7. Only the last method is called; the others are
/// placeholders that keep it in the right vtable slot.
#[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    fn get_mix_format(&self) -> HRESULT;
    fn get_device_format(&self) -> HRESULT;
    fn reset_device_format(&self) -> HRESULT;
    fn set_device_format(&self) -> HRESULT;
    fn get_processing_period(&self) -> HRESULT;
    fn set_processing_period(&self) -> HRESULT;
    fn get_share_mode(&self) -> HRESULT;
    fn set_share_mode(&self) -> HRESULT;
    fn get_property_value(&self) -> HRESULT;
    fn set_property_value(&self) -> HRESULT;
    fn set_default_endpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
}

pub struct Audio {
    enumerator: IMMDeviceEnumerator,
}

impl Audio {
    pub fn new() -> Result<Self> {
        let enumerator = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
        Ok(Self { enumerator })
    }

    /// Every known output, including unplugged and disabled ones.
    pub fn all_outputs(&self) -> Result<Vec<Device>> {
        unsafe {
            let list = self
                .enumerator
                .EnumAudioEndpoints(eRender, DEVICE_STATE(DEVICE_STATEMASK_ALL))?;
            // A device may vanish while we iterate; skip it instead of failing.
            Ok((0..list.GetCount()?)
                .filter_map(|i| describe(&list.Item(i).ok()?).ok())
                .collect())
        }
    }

    pub fn active_outputs(&self) -> Result<Vec<Device>> {
        let mut list = self.all_outputs()?;
        list.retain(|d| d.active);
        Ok(list)
    }

    /// The current default. The console role is the one Windows' own UI shows;
    /// other tools sometimes move the multimedia role without it.
    pub fn default_output(&self) -> Option<Device> {
        unsafe {
            describe(&self.enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?).ok()
        }
    }

    /// Make `id` the default output, optionally for calls too.
    ///
    /// Checks the result afterwards: Windows can accept the request and still
    /// ignore it (approach borrowed from BetterTrumpet's AudioEndpointHelper).
    pub fn set_default(&self, id: &str, communications: bool) -> std::result::Result<(), String> {
        self.request_default(id, communications).map_err(|e| e.message())?;
        match self.default_output() {
            Some(d) if d.id.eq_ignore_ascii_case(id) => Ok(()),
            _ => Err("Windows ignored the request".into()),
        }
    }

    fn request_default(&self, id: &str, communications: bool) -> Result<()> {
        let id = HSTRING::from(id);
        unsafe {
            let policy: IPolicyConfig = CoCreateInstance(&POLICY_CONFIG_CLIENT, None, CLSCTX_ALL)?;
            for role in [eConsole, eMultimedia, eCommunications] {
                if role != eCommunications || communications {
                    policy.set_default_endpoint(PCWSTR(id.as_ptr()), role).ok()?;
                }
            }
        }
        Ok(())
    }

    /// Post `msg` to `hwnd` whenever the default output changes. Stays
    /// registered for the life of the process.
    pub fn watch_default(&self, hwnd: HWND, msg: u32) -> Result<()> {
        let client: IMMNotificationClient = Watcher { hwnd: hwnd.0 as isize, msg }.into();
        unsafe { self.enumerator.RegisterEndpointNotificationCallback(&client)? };
        std::mem::forget(client);
        Ok(())
    }
}

unsafe fn describe(device: &IMMDevice) -> Result<Device> {
    let raw = device.GetId()?;
    let id = raw.to_string();
    CoTaskMemFree(Some(raw.0 as *const c_void));
    let value = device.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?;
    let raw = PropVariantToStringAlloc(&value)?;
    let name = raw.to_string().unwrap_or_default();
    CoTaskMemFree(Some(raw.0 as *const c_void));
    Ok(Device {
        id: id?,
        name: if name.is_empty() { "Unknown device".into() } else { name },
        active: device.GetState()? == DEVICE_STATE_ACTIVE,
    })
}

/// The id that follows `current` in `ids`, wrapping around. Starts from the
/// top if `current` isn't in the list; None if there is nowhere to go.
pub fn next_in_cycle<'a>(ids: &[&'a str], current: Option<&str>) -> Option<&'a str> {
    let next = match ids.iter().position(|id| Some(*id) == current) {
        Some(i) => ids[(i + 1) % ids.len()],
        None => *ids.first()?,
    };
    (Some(next) != current).then_some(next)
}

#[implement(IMMNotificationClient)]
struct Watcher {
    hwnd: isize,
    msg: u32,
}

// Called on a system thread, so only post a message.
impl IMMNotificationClient_Impl for Watcher_Impl {
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _: &PCWSTR) -> Result<()> {
        if flow == eRender && role == eConsole {
            unsafe {
                let hwnd = HWND(self.hwnd as *mut c_void);
                let _ = PostMessageW(Some(hwnd), self.msg, WPARAM(0), LPARAM(0));
            }
        }
        Ok(())
    }
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        Ok(())
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::next_in_cycle;

    #[test]
    fn cycles_and_wraps() {
        let ids = ["a", "b", "c"];
        assert_eq!(next_in_cycle(&ids, Some("a")), Some("b"));
        assert_eq!(next_in_cycle(&ids, Some("c")), Some("a"));
    }

    #[test]
    fn starts_at_top_when_current_is_excluded() {
        assert_eq!(next_in_cycle(&["a", "b"], Some("x")), Some("a"));
        assert_eq!(next_in_cycle(&["a"], None), Some("a"));
    }

    #[test]
    fn nowhere_to_go() {
        assert_eq!(next_in_cycle(&["a"], Some("a")), None);
        assert_eq!(next_in_cycle(&[], Some("a")), None);
    }
}
