use crate::audio::Device;
use windows::{
    core::{w, Result, PCWSTR},
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, E_INVALIDARG},
        System::Registry::*,
    },
};

// One value per user. Store the display name only so unplugged devices remain identifiable.
const KEY: PCWSTR = w!("Software\\MicReady");
const VALUE: PCWSTR = w!("Input");

fn decode(value: &str) -> Result<Option<Device>> {
    if value == "default" {
        return Ok(None);
    }
    let (id, name) = value.split_once('\n').ok_or(E_INVALIDARG)?;
    if id.is_empty() || value.contains('\0') {
        return Err(E_INVALIDARG.into());
    }
    Ok(Some(Device {
        id: id.to_owned(),
        name: name.to_owned(),
    }))
}

pub fn read() -> Result<Option<Device>> {
    let mut buf = vec![0u16; 16384];
    let mut bytes = (buf.len() * 2) as u32;
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            KEY,
            VALUE,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if result == ERROR_FILE_NOT_FOUND || result == ERROR_PATH_NOT_FOUND {
        return Ok(None);
    }
    result.ok()?;
    let chars = &buf[..bytes as usize / 2];
    let value =
        String::from_utf16(chars.strip_suffix(&[0]).unwrap_or(chars)).map_err(|_| E_INVALIDARG)?;
    decode(&value)
}

pub fn save(target: Option<&Device>) -> Result<()> {
    let value = match target {
        Some(d) => format!("{}\n{}", d.id, d.name),
        None => "default".to_owned(),
    };
    let data: Vec<u16> = value.encode_utf16().chain([0]).collect();
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            KEY,
            VALUE,
            REG_SZ.0,
            Some(data.as_ptr().cast()),
            (data.len() * 2) as u32,
        )
        .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_explicit_default_follows_windows() {
        assert!(decode("default").unwrap().is_none());
        for invalid in ["", "unknown", "\nmissing", "x\na\0b"] {
            assert!(decode(invalid).is_err());
        }
    }
    #[test]
    fn keeps_name_separate_from_endpoint() {
        let selected = decode("test-id\n录音 & Voice").unwrap().unwrap();
        assert_eq!(selected.id, "test-id");
        assert_eq!(selected.name, "录音 & Voice");
    }
}
