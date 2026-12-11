//! Reads the system state that job safeguards act on: whether the screen is
//! locked, and the battery level.
//!
//! Each probe returns `None` when the answer isn't available (no battery, an
//! unsupported desktop), and callers treat that as "nothing to act on".
//!
//! * macOS: the CoreGraphics session dictionary and IOKit power sources.
//!   Both are allowed in the App Sandbox.
//! * Windows: `WTSQuerySessionInformationW` and `GetSystemPowerStatus`.
//! * Linux: logind's `LockedHint` (via `loginctl`), which GNOME, KDE and most
//!   lockers that talk to logind set, and `/sys/class/power_supply`.

/// The battery's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battery {
    /// Charge, 0-100.
    pub percent: u8,
    /// Running on battery rather than mains power.
    pub discharging: bool,
}

/// Whether the screen is locked, or `None` if that can't be told.
pub fn screen_locked() -> Option<bool> {
    imp::screen_locked()
}

/// The battery's state, or `None` if there is no battery (or it can't be read).
pub fn battery() -> Option<Battery> {
    imp::battery()
}

#[cfg(target_os = "macos")]
mod imp {
    use super::Battery;
    use objc2_core_foundation::CFString;
    use std::ffi::c_void;

    type CFTypeRef = *const c_void;
    const K_CF_NUMBER_SINT32: isize = 3;

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(cf: CFTypeRef);
        fn CFDictionaryGetValue(dict: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
        fn CFBooleanGetValue(boolean: CFTypeRef) -> u8;
        fn CFArrayGetCount(array: CFTypeRef) -> isize;
        fn CFArrayGetValueAtIndex(array: CFTypeRef, index: isize) -> CFTypeRef;
        fn CFNumberGetValue(number: CFTypeRef, kind: isize, out: *mut c_void) -> u8;
        fn CFEqual(a: CFTypeRef, b: CFTypeRef) -> u8;
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGSessionCopyCurrentDictionary() -> CFTypeRef;
    }

    #[link(name = "IOKit", kind = "framework")]
    extern "C" {
        fn IOPSCopyPowerSourcesInfo() -> CFTypeRef;
        fn IOPSCopyPowerSourcesList(blob: CFTypeRef) -> CFTypeRef;
        fn IOPSGetPowerSourceDescription(blob: CFTypeRef, source: CFTypeRef) -> CFTypeRef;
    }

    fn cf(s: &CFString) -> CFTypeRef {
        (s as *const CFString).cast()
    }

    /// Reads an integer value from a CFDictionary.
    ///
    /// SAFETY: `dict` must be a valid CFDictionary.
    unsafe fn int(dict: CFTypeRef, key: &'static str) -> Option<i32> {
        let key = CFString::from_static_str(key);
        let value = CFDictionaryGetValue(dict, cf(&key));
        let mut out = 0i32;
        (!value.is_null() && CFNumberGetValue(value, K_CF_NUMBER_SINT32, (&mut out as *mut i32).cast()) != 0)
            .then_some(out)
    }

    /// SAFETY: `dict` must be a valid CFDictionary.
    unsafe fn string_is(dict: CFTypeRef, key: &'static str, expected: &'static str) -> bool {
        let key = CFString::from_static_str(key);
        let expected = CFString::from_static_str(expected);
        let value = CFDictionaryGetValue(dict, cf(&key));
        !value.is_null() && CFEqual(value, cf(&expected)) != 0
    }

    pub fn screen_locked() -> Option<bool> {
        // SAFETY: the dictionary is ours (Copy rule) and released below; the
        // value it holds is borrowed from it.
        unsafe {
            let session = CGSessionCopyCurrentDictionary();
            if session.is_null() {
                return None;
            }
            let key = CFString::from_static_str("CGSSessionScreenIsLocked");
            let value = CFDictionaryGetValue(session, cf(&key));
            // The key is only present while locked.
            let locked = !value.is_null() && CFBooleanGetValue(value) != 0;
            CFRelease(session);
            Some(locked)
        }
    }

    pub fn battery() -> Option<Battery> {
        // SAFETY: the blob and list are ours (Copy rule) and released below;
        // descriptions are borrowed from the blob.
        unsafe {
            let blob = IOPSCopyPowerSourcesInfo();
            if blob.is_null() {
                return None;
            }
            let list = IOPSCopyPowerSourcesList(blob);
            let mut found = None;
            if !list.is_null() {
                for i in 0..CFArrayGetCount(list) {
                    let desc = IOPSGetPowerSourceDescription(blob, CFArrayGetValueAtIndex(list, i));
                    if desc.is_null() || !string_is(desc, "Type", "InternalBattery") {
                        continue;
                    }
                    let (Some(current), Some(max)) = (int(desc, "Current Capacity"), int(desc, "Max Capacity"))
                    else {
                        continue;
                    };
                    if max > 0 {
                        found = Some(Battery {
                            percent: (current * 100 / max).clamp(0, 100) as u8,
                            discharging: string_is(desc, "Power Source State", "Battery Power"),
                        });
                        break;
                    }
                }
                CFRelease(list);
            }
            CFRelease(blob);
            found
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::Battery;
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    use windows_sys::Win32::System::RemoteDesktop::{
        WTSFreeMemory, WTSQuerySessionInformationW, WTSSessionInfoEx, WTSINFOEXW, WTS_CURRENT_SERVER_HANDLE,
        WTS_CURRENT_SESSION,
    };

    /// `SessionFlags` value for a locked session (Windows 8 and later).
    const WTS_SESSIONSTATE_LOCK: i32 = 0;

    pub fn screen_locked() -> Option<bool> {
        let mut buffer = std::ptr::null_mut();
        let mut bytes = 0u32;
        // SAFETY: valid out-pointers; the buffer is freed with WTSFreeMemory.
        unsafe {
            let ok = WTSQuerySessionInformationW(
                WTS_CURRENT_SERVER_HANDLE,
                WTS_CURRENT_SESSION,
                WTSSessionInfoEx,
                &mut buffer,
                &mut bytes,
            );
            if ok == 0 || buffer.is_null() {
                return None;
            }
            let info = &*(buffer as *const WTSINFOEXW);
            let locked = (info.Level == 1)
                .then(|| info.Data.WTSInfoExLevel1.SessionFlags == WTS_SESSIONSTATE_LOCK);
            WTSFreeMemory(buffer.cast());
            locked
        }
    }

    pub fn battery() -> Option<Battery> {
        let mut status: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
        // SAFETY: valid out-pointer.
        if unsafe { GetSystemPowerStatus(&mut status) } == 0 {
            return None;
        }
        // 128: no system battery; 255: unknown.
        if status.BatteryFlag & 128 != 0 || status.BatteryFlag == 255 || status.BatteryLifePercent > 100 {
            return None;
        }
        Some(Battery {
            percent: status.BatteryLifePercent,
            discharging: status.ACLineStatus == 0,
        })
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use super::Battery;
    use std::fs;
    use std::process::Command;

    pub fn screen_locked() -> Option<bool> {
        // "auto" is the caller's own session, when XDG_SESSION_ID isn't set.
        let session = std::env::var("XDG_SESSION_ID").unwrap_or_else(|_| "auto".into());
        let out = Command::new("loginctl")
            .args(["show-session", &session, "--property=LockedHint", "--value"])
            .output()
            .ok()?;
        match std::str::from_utf8(&out.stdout).ok()?.trim() {
            "yes" => Some(true),
            "no" => Some(false),
            _ => None,
        }
    }

    pub fn battery() -> Option<Battery> {
        let mut percents = Vec::new();
        let mut discharging = false;
        for entry in fs::read_dir("/sys/class/power_supply").ok()?.flatten() {
            let path = entry.path();
            let read = |name: &str| fs::read_to_string(path.join(name)).ok().map(|s| s.trim().to_string());
            // Skip peripherals (mice, headsets) that also report batteries.
            if read("type").as_deref() != Some("Battery") || read("scope").as_deref() == Some("Device") {
                continue;
            }
            if let Some(pct) = read("capacity").and_then(|s| s.parse::<u8>().ok()) {
                percents.push(pct.min(100));
                discharging |= read("status").as_deref() == Some("Discharging");
            }
        }
        if percents.is_empty() {
            return None;
        }
        let total: u32 = percents.iter().map(|&p| u32::from(p)).sum();
        Some(Battery {
            percent: (total / percents.len() as u32) as u8,
            discharging,
        })
    }
}

#[cfg(not(any(unix, windows)))]
mod imp {
    use super::Battery;

    pub fn screen_locked() -> Option<bool> {
        None
    }

    pub fn battery() -> Option<Battery> {
        None
    }
}
