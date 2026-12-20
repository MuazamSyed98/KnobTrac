//! Raw Input helpers: identify a device and decode the Consumer usages in one report.
//! (Same technique as knobtrac-diag; to be shared in one crate when the UI arrives.)

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::null_mut;

use windows_sys::Win32::Devices::HumanInterfaceDevice::{
    HidP_GetUsagesEx, HidP_Input, HidP_MaxUsageListLength, HIDP_STATUS_SUCCESS, USAGE_AND_PAGE,
};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::UI::Input::{
    GetRawInputDeviceInfoW, GetRawInputDeviceList, RAWINPUTDEVICELIST, RIDI_DEVICEINFO,
    RIDI_DEVICENAME, RIDI_PREPARSEDDATA, RID_DEVICE_INFO, RIM_TYPEHID,
};

use super::from_wide;
use knobtrac_core::device::{DeviceIdentity, DeviceInstance};

const FAILED: u32 = u32::MAX;

fn device_name(h: HANDLE) -> Option<String> {
    // SAFETY: size is in characters for RIDI_DEVICENAME.
    unsafe {
        let mut size = 0u32;
        GetRawInputDeviceInfoW(h, RIDI_DEVICENAME, null_mut(), &mut size);
        if size == 0 {
            return None;
        }
        let mut buf = vec![0u16; size as usize + 1];
        if GetRawInputDeviceInfoW(
            h,
            RIDI_DEVICENAME,
            buf.as_mut_ptr() as *mut c_void,
            &mut size,
        ) == FAILED
        {
            return None;
        }
        Some(from_wide(&buf))
    }
}

/// Identity of a HID collection by its Raw Input handle. Keyboards and mice return None.
pub fn hid_instance(handle: usize) -> Option<DeviceInstance> {
    let h = handle as HANDLE;
    let path = device_name(h)?;
    // SAFETY: cbSize set before the call; the hid union field is read only when dwType is HID.
    unsafe {
        let mut info: RID_DEVICE_INFO = zeroed();
        info.cbSize = size_of::<RID_DEVICE_INFO>() as u32;
        let mut size = info.cbSize;
        if GetRawInputDeviceInfoW(
            h,
            RIDI_DEVICEINFO,
            &mut info as *mut _ as *mut c_void,
            &mut size,
        ) == FAILED
        {
            return None;
        }
        if info.dwType != RIM_TYPEHID {
            return None;
        }
        let hid = info.Anonymous.hid;
        Some(DeviceInstance {
            source: handle as u64,
            identity: DeviceIdentity {
                vendor_id: hid.dwVendorId as u16,
                product_id: hid.dwProductId as u16,
                usage_page: hid.usUsagePage,
                usage: hid.usUsage,
            },
            name: format!(
                "{:04X}:{:04X}",
                hid.dwVendorId as u16, hid.dwProductId as u16
            ),
            path,
        })
    }
}

/// Every HID collection currently connected.
pub fn present_hid() -> Vec<DeviceInstance> {
    // SAFETY: count first, then a buffer of exactly that many entries.
    unsafe {
        let entry = size_of::<RAWINPUTDEVICELIST>() as u32;
        let mut count = 0u32;
        if GetRawInputDeviceList(null_mut(), &mut count, entry) == FAILED || count == 0 {
            return Vec::new();
        }
        let mut list: Vec<RAWINPUTDEVICELIST> = (0..count).map(|_| zeroed()).collect();
        let got = GetRawInputDeviceList(list.as_mut_ptr(), &mut count, entry);
        if got == FAILED {
            return Vec::new();
        }
        list.truncate(got as usize);
        list.iter()
            .filter(|d| d.dwType == RIM_TYPEHID)
            .filter_map(|d| hid_instance(d.hDevice as usize))
            .collect()
    }
}

pub fn preparsed(handle: usize) -> Option<Vec<u64>> {
    // SAFETY: size is in bytes for RIDI_PREPARSEDDATA; u64 storage keeps it aligned.
    unsafe {
        let mut size = 0u32;
        GetRawInputDeviceInfoW(handle as HANDLE, RIDI_PREPARSEDDATA, null_mut(), &mut size);
        if size == 0 {
            return None;
        }
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        if GetRawInputDeviceInfoW(
            handle as HANDLE,
            RIDI_PREPARSEDDATA,
            buf.as_mut_ptr() as *mut c_void,
            &mut size,
        ) == FAILED
        {
            return None;
        }
        Some(buf)
    }
}

/// Active Consumer-page (0x0C) usages in one report. Empty means a neutral report.
pub fn consumer_usages(pp: &[u64], report: &mut [u8]) -> Vec<u16> {
    let ppd = pp.as_ptr() as _;
    // SAFETY: preparsed data from Windows for this device; report is one mutable report copy.
    unsafe {
        let max = HidP_MaxUsageListLength(HidP_Input, 0, ppd);
        if max == 0 {
            return Vec::new();
        }
        let mut list = vec![
            USAGE_AND_PAGE {
                Usage: 0,
                UsagePage: 0
            };
            max as usize
        ];
        let mut len = max;
        if HidP_GetUsagesEx(
            HidP_Input,
            0,
            list.as_mut_ptr(),
            &mut len,
            ppd,
            report.as_mut_ptr() as _,
            report.len() as u32,
        ) != HIDP_STATUS_SUCCESS
        {
            return Vec::new();
        }
        list[..len as usize]
            .iter()
            .filter(|u| u.UsagePage == 0x0C)
            .map(|u| u.Usage)
            .collect()
    }
}
