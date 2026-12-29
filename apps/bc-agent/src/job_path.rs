//! `sidle-path.dll`, built by `build.rs` for Windows: `GetFinalPathNameByHandleW` for the
//! toolchains Sidle fetches (`tools.rs`), whose programs `pe.rs` points here.
//!
//! On many Windows versions an AppContainer may open a file but not ask which drive letter
//! it is under, and cargo, Java, clang and Python ask all the time. The agent asks once,
//! outside, and passes the answer in `SIDLE_DRIVES` (`\Device\HarddiskVolume3|C:;…`).
//! Nothing is opened here that the job could not open: only the name's spelling changes.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;

const ACCESS_DENIED: u32 = 5;
const VOLUME_NAME_MASK: u32 = 7;
const VOLUME_NAME_NT: u32 = 2;

#[link(name = "kernel32")]
extern "system" {
    fn GetFinalPathNameByHandleW(file: *mut c_void, path: *mut u16, size: u32, flags: u32) -> u32;
    fn GetLastError() -> u32;
    fn SetLastError(code: u32);
}

/// # Safety
/// The contract of `GetFinalPathNameByHandleW`.
#[no_mangle]
pub unsafe extern "system" fn sidle_final_path(file: *mut c_void, path: *mut u16, size: u32, flags: u32) -> u32 {
    let length = GetFinalPathNameByHandleW(file, path, size, flags);
    if length != 0 || flags & VOLUME_NAME_MASK != 0 || GetLastError() != ACCESS_DENIED {
        return length;
    }
    let mut name = vec![0u16; 32768];
    let length = GetFinalPathNameByHandleW(file, name.as_mut_ptr(), name.len() as u32, flags | VOLUME_NAME_NT) as usize;
    let found = name.get(..length).filter(|n| !n.is_empty()).and_then(with_drive);
    let Some(found) = found else {
        SetLastError(ACCESS_DENIED);
        return 0;
    };
    SetLastError(0);
    if found.len() >= size as usize {
        return found.len() as u32 + 1;
    }
    std::ptr::copy_nonoverlapping(found.as_ptr(), path, found.len());
    *path.add(found.len()) = 0;
    found.len() as u32
}

/// `\Device\HarddiskVolume3\a` as `\\?\C:\a`.
fn with_drive(name: &[u16]) -> Option<Vec<u16>> {
    let drives: Vec<u16> = std::env::var_os("SIDLE_DRIVES")?.encode_wide().collect();
    drives.split(|c| *c == b';' as u16).find_map(|entry| {
        let bar = entry.iter().position(|c| *c == b'|' as u16)?;
        let rest = name.strip_prefix(&entry[..bar])?;
        (rest.first() == Some(&(b'\\' as u16))).then(|| r"\\?\".encode_utf16().chain(entry[bar + 1..].iter().copied()).chain(rest.iter().copied()).collect())
    })
}
