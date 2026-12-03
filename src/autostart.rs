//! Автозапуск через HKCU\Software\Microsoft\Windows\CurrentVersion\Run.

use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::core::PCWSTR;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const VALUE_NAME: &str = "RustShot";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn key_path() -> Vec<u16> {
    wide(RUN_KEY)
}

pub fn is_enabled() -> bool {
    value(VALUE_NAME).is_some()
}

pub fn set(enable: bool) -> Result<(), String> {
    set_named(VALUE_NAME, enable)
}

/// Содержимое значения (путь до exe в кавычках).
fn value(name: &str) -> Option<String> {
    let path = key_path();
    let val = wide(name);
    unsafe {
        let mut key = HKEY(std::ptr::null_mut());
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR::from_raw(path.as_ptr()),
            0,
            KEY_QUERY_VALUE,
            &mut key,
        )
        .is_err()
        {
            return None;
        }

        let name_ptr = PCWSTR::from_raw(val.as_ptr());
        let mut size = 0u32;
        let out = if RegQueryValueExW(key, name_ptr, None, None, None, Some(&mut size)).is_ok()
            && size >= 2
        {
            let mut buf = vec![0u8; size as usize];
            let mut sz = size;
            if RegQueryValueExW(
                key,
                name_ptr,
                None,
                None,
                Some(buf.as_mut_ptr()),
                Some(&mut sz),
            )
            .is_ok()
            {
                let mut units: Vec<u16> = buf
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .collect();
                if let Some(end) = units.iter().position(|&c| c == 0) {
                    units.truncate(end);
                }
                Some(String::from_utf16_lossy(&units))
            } else {
                None
            }
        } else {
            None
        };
        let _ = RegCloseKey(key);
        out
    }
}

fn set_named(name: &str, enable: bool) -> Result<(), String> {
    let path = key_path();
    let val = wide(name);

    // данные считаем до открытия ключа, чтобы не утечь через early return
    let data: Vec<u8> = if enable {
        let exe = std::env::current_exe().map_err(|e| format!("exe: {e}"))?;
        format!("\"{}\"", exe.display())
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect()
    } else {
        Vec::new()
    };

    unsafe {
        let mut key = HKEY(std::ptr::null_mut());
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR::from_raw(path.as_ptr()),
            0,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE | KEY_QUERY_VALUE,
            None,
            &mut key,
            None,
        )
        .ok()
        .map_err(|e| format!("реестр: {e}"))?;

        let name_ptr = PCWSTR::from_raw(val.as_ptr());
        let result = if enable {
            RegSetValueExW(key, name_ptr, 0, REG_SZ, Some(&data))
                .ok()
                .map_err(|e| format!("реестр: {e}"))
        } else {
            let r = RegDeleteValueW(key, name_ptr);
            // ERROR_FILE_NOT_FOUND: значения и так нет — это не ошибка
            if r.is_ok() || r.0 == 2 {
                Ok(())
            } else {
                Err(format!("реестр: {}", windows::core::Error::from(r)))
            }
        };
        let _ = RegCloseKey(key);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autostart_roundtrip() {
        let name = "RustShotSelfTest";
        let _ = set_named(name, false);
        assert!(value(name).is_none());

        set_named(name, true).expect("не записалось");
        let v = value(name).expect("значение пропало");
        assert!(v.starts_with('"') && v.ends_with('"'), "значение: {v}");

        set_named(name, false).expect("не удалилось");
        assert!(value(name).is_none());
    }
}
