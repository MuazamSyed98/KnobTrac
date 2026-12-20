//! Windows Raw Input: device listing and a read-only event monitor.
//!
//! Read-only by construction:
//! * Registration never uses RIDEV_NOLEGACY or RIDEV_CAPTUREMOUSE, so Windows keeps
//!   delivering every key, volume change and mute exactly as before.
//! * Device handles are opened with access 0 only to read product strings.
//! * Ordinary typing is filtered out on this thread and never leaves it.
//!
//! Rust note: everything that calls into Windows is `unsafe` because the compiler can't check
//! what a C API does with the pointers we pass. The rule followed here is to keep each unsafe
//! block small, make buffers the size Windows asked for, and copy data into owned Rust values
//! (`String`, `Vec`) before it leaves the function.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Instant;

use windows_sys::Win32::Devices::HumanInterfaceDevice::{
    HidD_GetManufacturerString, HidD_GetProductString, HidP_GetCaps, HidP_GetUsageValue,
    HidP_GetUsagesEx, HidP_GetValueCaps, HidP_Input, HidP_MaxUsageListLength, HIDP_CAPS,
    HIDP_STATUS_SUCCESS, HIDP_VALUE_CAPS, USAGE_AND_PAGE,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, LRESULT, WPARAM,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::{
    GetRawInputData, GetRawInputDeviceInfoW, GetRawInputDeviceList, RegisterRawInputDevices,
    HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTDEVICELIST, RAWINPUTHEADER, RIDEV_DEVNOTIFY,
    RIDEV_INPUTSINK, RIDI_DEVICEINFO, RIDI_DEVICENAME, RIDI_PREPARSEDDATA, RID_DEVICE_INFO,
    RID_INPUT, RIM_TYPEHID, RIM_TYPEKEYBOARD, RIM_TYPEMOUSE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassExW,
    TranslateMessage, GIDC_ARRIVAL, HWND_MESSAGE, MSG, RI_KEY_BREAK, RI_MOUSE_WHEEL, WM_INPUT,
    WM_INPUT_DEVICE_CHANGE, WNDCLASSEXW,
};

use crate::events::{
    parse_path, vk_name, DeviceInfo, DeviceKind, Event, EventKind, Handle, HidValue,
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

const FAILED: u32 = u32::MAX;

pub fn list_devices() -> Vec<DeviceInfo> {
    // SAFETY: first call asks for the count, second fills a buffer of exactly that many entries.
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
        let mut out: Vec<DeviceInfo> = list
            .iter()
            .filter_map(|d| device_info(d.hDevice as Handle))
            .collect();
        out.sort_by(|a, b| {
            a.physical_key()
                .cmp(&b.physical_key())
                .then(a.path.cmp(&b.path))
        });
        out
    }
}

pub fn device_info(handle: Handle) -> Option<DeviceInfo> {
    let h = handle as HANDLE;
    let path = device_name(h)?;
    // SAFETY: RID_DEVICE_INFO is plain data; cbSize must be set before the call.
    let info = unsafe {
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
        info
    };
    let (pvid, ppid, interface, collection) = parse_path(&path);
    let mut dev = DeviceInfo {
        handle,
        kind: DeviceKind::Hid,
        path: path.clone(),
        product: None,
        manufacturer: None,
        vendor_id: pvid,
        product_id: ppid,
        usage_page: None,
        usage: None,
        interface,
        collection,
    };
    // SAFETY: the union variant read matches dwType, as documented for RID_DEVICE_INFO.
    unsafe {
        match info.dwType {
            RIM_TYPEHID => {
                let hid = info.Anonymous.hid;
                dev.vendor_id = Some(hid.dwVendorId as u16);
                dev.product_id = Some(hid.dwProductId as u16);
                dev.usage_page = Some(hid.usUsagePage);
                dev.usage = Some(hid.usUsage);
            }
            RIM_TYPEKEYBOARD => {
                dev.kind = DeviceKind::Keyboard;
                dev.usage_page = Some(0x01);
                dev.usage = Some(0x06);
            }
            RIM_TYPEMOUSE => {
                dev.kind = DeviceKind::Mouse;
                dev.usage_page = Some(0x01);
                dev.usage = Some(0x02);
            }
            _ => {}
        }
    }
    let (product, manufacturer) = hid_strings(&path);
    dev.product = product;
    dev.manufacturer = manufacturer;
    Some(dev)
}

fn device_name(h: HANDLE) -> Option<String> {
    // SAFETY: size is in characters for RIDI_DEVICENAME; buffer gets one extra for safety.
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

/// Product and manufacturer strings. Opens the device with access 0 (query only). Windows
/// often refuses this for keyboards and mice it owns exclusively; that's fine, we skip them.
fn hid_strings(path: &str) -> (Option<String>, Option<String>) {
    let w = wide(path);
    // SAFETY: path is NUL-terminated; buffers are fixed arrays whose byte length we pass.
    unsafe {
        let h = CreateFileW(
            w.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            null(),
            OPEN_EXISTING,
            0,
            null_mut(),
        );
        if h == INVALID_HANDLE_VALUE {
            return (None, None);
        }
        let mut buf = [0u16; 256];
        let product =
            if HidD_GetProductString(h, buf.as_mut_ptr() as *mut c_void, (buf.len() * 2) as u32)
                != 0
            {
                Some(from_wide(&buf)).filter(|s| !s.trim().is_empty())
            } else {
                None
            };
        let mut buf = [0u16; 256];
        let manufacturer = if HidD_GetManufacturerString(
            h,
            buf.as_mut_ptr() as *mut c_void,
            (buf.len() * 2) as u32,
        ) != 0
        {
            Some(from_wide(&buf)).filter(|s| !s.trim().is_empty())
        } else {
            None
        };
        CloseHandle(h);
        (product, manufacturer)
    }
}

/// Preparsed report descriptor, stored as u64 words so HidP_* sees an aligned buffer.
fn preparsed(handle: Handle) -> Option<Vec<u64>> {
    // SAFETY: size is in bytes for RIDI_PREPARSEDDATA; buffer is at least that big.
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

fn sign_extend(v: u32, bits: u16) -> i32 {
    if bits == 0 || bits >= 32 {
        return v as i32;
    }
    let shift = 32 - bits as u32;
    ((v << shift) as i32) >> shift
}

/// Decode one input report with the device's own descriptor: active button usages plus
/// every value field (relative ones are what a dial would use).
fn decode_report(pp: &[u64], report: &mut [u8]) -> (Vec<(u16, u16)>, Vec<HidValue>) {
    let ppd = pp.as_ptr() as _;
    let mut usages = Vec::new();
    let mut values = Vec::new();
    // SAFETY: preparsed data came from Windows for this device; report is a mutable copy of
    // exactly one report as HidP_* requires; list lengths are passed alongside the buffers.
    unsafe {
        let max = HidP_MaxUsageListLength(HidP_Input, 0, ppd);
        if max > 0 {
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
            ) == HIDP_STATUS_SUCCESS
            {
                usages = list[..len as usize]
                    .iter()
                    .map(|u| (u.UsagePage, u.Usage))
                    .collect();
            }
        }
        let mut caps: HIDP_CAPS = zeroed();
        if HidP_GetCaps(ppd, &mut caps) != HIDP_STATUS_SUCCESS {
            return (usages, values);
        }
        let mut n = caps.NumberInputValueCaps;
        if n == 0 {
            return (usages, values);
        }
        let mut vcaps: Vec<HIDP_VALUE_CAPS> = (0..n).map(|_| zeroed()).collect();
        if HidP_GetValueCaps(HidP_Input, vcaps.as_mut_ptr(), &mut n, ppd) != HIDP_STATUS_SUCCESS {
            return (usages, values);
        }
        for vc in &vcaps[..n as usize] {
            let (lo, hi) = if vc.IsRange != 0 {
                (vc.Anonymous.Range.UsageMin, vc.Anonymous.Range.UsageMax)
            } else {
                (vc.Anonymous.NotRange.Usage, vc.Anonymous.NotRange.Usage)
            };
            for u in lo..=hi.min(lo.saturating_add(32)) {
                let mut raw = 0u32;
                // Fails harmlessly with "incompatible report id" for fields in other reports.
                if HidP_GetUsageValue(
                    HidP_Input,
                    vc.UsagePage,
                    0,
                    u,
                    &mut raw,
                    ppd,
                    report.as_mut_ptr() as _,
                    report.len() as u32,
                ) == HIDP_STATUS_SUCCESS
                {
                    let value = if vc.LogicalMin < 0 {
                        sign_extend(raw, vc.BitSize)
                    } else {
                        raw as i32
                    };
                    values.push(HidValue {
                        page: vc.UsagePage,
                        usage: u,
                        value,
                        relative: vc.IsAbsolute == 0,
                    });
                }
            }
        }
    }
    (usages, values)
}

pub struct MonitorConfig {
    /// Extra HID top-level collections to register, e.g. a vendor page on the knob.
    pub extra_usages: Vec<(u16, u16)>,
    /// Record mouse wheel only from these handles (a knob that pretends to be a mouse).
    pub wheel_from: HashSet<Handle>,
    /// Record every key from these handles: the chosen knob's own keyboard part. A knob is not
    /// a typing keyboard, so this never captures typing; other keyboards stay filtered.
    pub all_keys_from: HashSet<Handle>,
}

struct MonitorState {
    tx: Sender<Event>,
    start: Instant,
    preparsed: HashMap<Handle, Option<Vec<u64>>>,
    wheel_from: HashSet<Handle>,
    all_keys_from: HashSet<Handle>,
}

thread_local! {
    // The window procedure is a plain C callback with no user pointer, so it reaches its
    // state through a thread-local. Only the monitor thread ever touches it.
    static STATE: RefCell<Option<MonitorState>> = const { RefCell::new(None) };
}

/// Start the monitor on its own thread (Raw Input is delivered to the thread that owns the
/// window). Returns a channel of events. The thread runs until the process exits.
pub fn start_monitor(cfg: MonitorConfig) -> Result<Receiver<Event>, String> {
    let (tx, rx) = channel();
    let (ready_tx, ready_rx) = channel();
    std::thread::spawn(move || {
        // SAFETY: see run_window; everything it touches lives on this thread.
        unsafe { run_window(cfg, tx, ready_tx) }
    });
    ready_rx
        .recv()
        .map_err(|_| "monitor thread exited".to_string())??;
    Ok(rx)
}

unsafe fn run_window(cfg: MonitorConfig, tx: Sender<Event>, ready: Sender<Result<(), String>>) {
    let hinst = GetModuleHandleW(null());
    let class = wide("knobTracDiagWindow");
    let mut wc: WNDCLASSEXW = zeroed();
    wc.cbSize = size_of::<WNDCLASSEXW>() as u32;
    wc.lpfnWndProc = Some(wndproc);
    wc.hInstance = hinst;
    wc.lpszClassName = class.as_ptr();
    if RegisterClassExW(&wc) == 0 {
        let _ = ready.send(Err(format!("RegisterClassExW failed ({})", GetLastError())));
        return;
    }
    // A message-only window: invisible, never takes focus, exists only to receive WM_INPUT.
    let hwnd: HWND = CreateWindowExW(
        0,
        class.as_ptr(),
        class.as_ptr(),
        0,
        0,
        0,
        0,
        0,
        HWND_MESSAGE,
        null_mut(),
        hinst,
        null(),
    );
    if hwnd.is_null() {
        let _ = ready.send(Err(format!("CreateWindowExW failed ({})", GetLastError())));
        return;
    }
    STATE.with(|s| {
        *s.borrow_mut() = Some(MonitorState {
            tx,
            start: Instant::now(),
            preparsed: HashMap::new(),
            wheel_from: cfg.wheel_from.clone(),
            all_keys_from: cfg.all_keys_from.clone(),
        })
    });

    // INPUTSINK: receive input even though our window is never in the foreground.
    // DEVNOTIFY: get WM_INPUT_DEVICE_CHANGE on plug/unplug.
    let flags = RIDEV_INPUTSINK | RIDEV_DEVNOTIFY;
    let mut wanted: Vec<(u16, u16)> = vec![(0x0C, 0x01), (0x01, 0x06), (0x01, 0x80)];
    if !cfg.wheel_from.is_empty() {
        wanted.push((0x01, 0x02));
    }
    for u in cfg.extra_usages {
        if !wanted.contains(&u) {
            wanted.push(u);
        }
    }
    let devs: Vec<RAWINPUTDEVICE> = wanted
        .iter()
        .map(|&(page, usage)| RAWINPUTDEVICE {
            usUsagePage: page,
            usUsage: usage,
            dwFlags: flags,
            hwndTarget: hwnd,
        })
        .collect();
    if RegisterRawInputDevices(
        devs.as_ptr(),
        devs.len() as u32,
        size_of::<RAWINPUTDEVICE>() as u32,
    ) == 0
    {
        let _ = ready.send(Err(format!(
            "RegisterRawInputDevices failed ({}) for {:X?}",
            GetLastError(),
            wanted
        )));
        return;
    }
    let _ = ready.send(Ok(()));

    let mut msg: MSG = zeroed();
    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_INPUT => handle_input(lparam as HRAWINPUT),
        WM_INPUT_DEVICE_CHANGE => {
            let kind = if wparam as u32 == GIDC_ARRIVAL {
                EventKind::DeviceArrived
            } else {
                EventKind::DeviceRemoved
            };
            emit(lparam as Handle, kind);
            return 0;
        }
        _ => {}
    }
    // WM_INPUT must still go to DefWindowProc so Windows can clean up the input buffer.
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn emit(device: Handle, kind: EventKind) {
    STATE.with(|s| {
        if let Some(st) = s.borrow().as_ref() {
            let t_ms = st.start.elapsed().as_secs_f64() * 1000.0;
            let _ = st.tx.send(Event { t_ms, device, kind });
        }
    });
}

unsafe fn handle_input(h: HRAWINPUT) {
    let header = size_of::<RAWINPUTHEADER>() as u32;
    let mut size = 0u32;
    GetRawInputData(h, RID_INPUT, null_mut(), &mut size, header);
    if size == 0 {
        return;
    }
    let mut buf = vec![0u64; (size as usize).div_ceil(8)];
    if GetRawInputData(
        h,
        RID_INPUT,
        buf.as_mut_ptr() as *mut c_void,
        &mut size,
        header,
    ) == FAILED
    {
        return;
    }
    let raw = &*(buf.as_ptr() as *const RAWINPUT);
    let device = raw.header.hDevice as Handle;
    match raw.header.dwType {
        RIM_TYPEKEYBOARD => {
            let k = raw.data.keyboard;
            // Privacy filter: from ordinary keyboards, anything that is not a volume/media/F13–F24
            // key is dropped here. Keys from the chosen knob itself are all kept.
            let from_knob = STATE.with(|s| {
                s.borrow()
                    .as_ref()
                    .is_some_and(|st| st.all_keys_from.contains(&device))
            });
            if vk_name(k.VKey).is_none() && !from_knob {
                return;
            }
            let down = k.Flags & (RI_KEY_BREAK as u16) == 0;
            emit(
                device,
                EventKind::Key {
                    vk: k.VKey,
                    make: k.MakeCode,
                    down,
                },
            );
        }
        RIM_TYPEMOUSE => {
            let wheel_ok = STATE.with(|s| {
                s.borrow()
                    .as_ref()
                    .is_some_and(|st| st.wheel_from.contains(&device))
            });
            if !wheel_ok {
                return;
            }
            let m = raw.data.mouse;
            let flags = m.Anonymous.Anonymous.usButtonFlags as u32;
            if flags & RI_MOUSE_WHEEL != 0 {
                emit(
                    device,
                    EventKind::Wheel {
                        delta: m.Anonymous.Anonymous.usButtonData as i16,
                    },
                );
            }
        }
        RIM_TYPEHID => {
            let hid = &raw.data.hid;
            let each = hid.dwSizeHid as usize;
            let count = hid.dwCount as usize;
            if each == 0 {
                return;
            }
            let base = hid.bRawData.as_ptr();
            let pp = STATE.with(|s| {
                let mut s = s.borrow_mut();
                let st = s.as_mut()?;
                st.preparsed
                    .entry(device)
                    .or_insert_with(|| preparsed(device))
                    .clone()
            });
            for i in 0..count {
                let mut report = std::slice::from_raw_parts(base.add(i * each), each).to_vec();
                let (usages, values) = match &pp {
                    Some(pp) => decode_report(pp, &mut report),
                    None => (Vec::new(), Vec::new()),
                };
                emit(
                    device,
                    EventKind::Hid {
                        usages,
                        values,
                        raw: report,
                    },
                );
            }
        }
        _ => {}
    }
}
