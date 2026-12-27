use std::os::windows::ffi::OsStrExt;
use windows::{
    core::{w, Result, PCWSTR},
    Win32::System::Registry::*,
};

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const NAME: PCWSTR = w!("MicReady");

fn command() -> Vec<u16> {
    let mut text = vec![34];
    text.extend(std::env::current_exe().unwrap().as_os_str().encode_wide());
    text.extend("\" /tray\0".encode_utf16());
    text
}

pub fn enabled() -> bool {
    let expected = command();
    let mut actual = vec![0u16; expected.len()];
    let mut size = (actual.len() * 2) as u32;
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN,
            NAME,
            RRF_RT_REG_SZ,
            None,
            Some(actual.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    result.is_ok() && actual == expected
}

// User action only.
pub fn toggle() -> Result<()> {
    unsafe {
        if enabled() {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME).ok()
        } else {
            let value = command();
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN,
                NAME,
                REG_SZ.0,
                Some(value.as_ptr().cast()),
                (value.len() * 2) as u32,
            )
            .ok()
        }
    }
}
