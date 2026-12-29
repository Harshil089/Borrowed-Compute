//! `sidle-path.dll`, built by `build.rs` for Windows: a few file functions for the
//! toolchains Sidle fetches (`tools.rs`), whose programs `pe.rs` points here.
//!
//! An AppContainer may use the files of its job but not list the folders above them
//! (`C:\`, `C:\Users`), nor, on many Windows versions, ask which drive letter a file is
//! under. Compilers and runtimes do both, only to spell a path in full, and stop when
//! refused. Each function here asks Windows first and, only when that is refused, answers
//! from what the job already knows: the path it passed in, and the drive letters, which the
//! agent looks up outside and passes in `SIDLE_DRIVES` (`\Device\HarddiskVolume3|C:;…`), with
//! the job's own drives in `SIDLE_JOB_DRIVES`.
//! Nothing is opened, listed or read that the job could not reach before.
//!
//! A program often loads code of its project, which asks the same (Next.js brings its
//! compiler as a Node module). So on loading, the DLL also takes these functions' places in
//! this process's kernel32, through which such code reaches them ([`take_places`]).

#![allow(clippy::missing_safety_doc)] // Each has the contract of the function it stands for.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::sync::atomic::{AtomicUsize, Ordering};

const ACCESS_DENIED: u32 = 5;
const VOLUME_NAME_MASK: u32 = 7;
const VOLUME_NAME_NT: u32 = 2;
const INVALID_HANDLE: *mut c_void = -1isize as *mut c_void;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
const FROM_ADDRESS_UNCHANGED: u32 = 4 | 2;
const BACKSLASH: u16 = b'\\' as u16;
const SLASH: u16 = b'/' as u16;

/// `WIN32_FIND_DATAW`.
#[repr(C)]
pub struct FindData {
    /// Attributes, times and size: what `GetFileAttributesExW` fills in, in the same order.
    about: [u32; 9],
    reserved: [u32; 2],
    name: [u16; 260],
    short_name: [u16; 14],
}

#[link(name = "kernel32")]
extern "system" {
    fn GetFinalPathNameByHandleW(file: *mut c_void, path: *mut u16, size: u32, flags: u32) -> u32;
    fn GetLongPathNameW(short: *const u16, long: *mut u16, size: u32) -> u32;
    fn FindFirstFileW(name: *const u16, data: *mut FindData) -> *mut c_void;
    fn GetVolumePathNameW(file: *const u16, volume: *mut u16, size: u32) -> i32;
    fn GetFileAttributesExW(name: *const u16, level: i32, about: *mut c_void) -> i32;
    fn GetModuleHandleExW(flags: u32, address: *const c_void, module: *mut *mut c_void) -> i32;
    fn GetModuleFileNameW(module: *mut c_void, name: *mut u16, size: u32) -> u32;
    fn GetModuleHandleW(name: *const u16) -> *mut c_void;
    fn VirtualProtect(address: *mut c_void, size: usize, access: u32, old: *mut u32) -> i32;
    fn GetLastError() -> u32;
    fn SetLastError(code: u32);
}

type FinalPath = unsafe extern "system" fn(*mut c_void, *mut u16, u32, u32) -> u32;
type LongPath = unsafe extern "system" fn(*const u16, *mut u16, u32) -> u32;
type FindFirst = unsafe extern "system" fn(*const u16, *mut FindData) -> *mut c_void;
type VolumePath = unsafe extern "system" fn(*const u16, *mut u16, u32) -> i32;

/// Windows' own functions, once this DLL has taken their places; 0 before.
static WINDOWS: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];

fn windows(index: usize, imported: usize) -> usize {
    match WINDOWS[index].load(Ordering::Acquire) {
        0 => imported,
        own => own,
    }
}

unsafe fn final_path(file: *mut c_void, path: *mut u16, size: u32, flags: u32) -> u32 {
    std::mem::transmute::<usize, FinalPath>(windows(0, GetFinalPathNameByHandleW as FinalPath as usize))(file, path, size, flags)
}

unsafe fn long_path(short: *const u16, long: *mut u16, size: u32) -> u32 {
    std::mem::transmute::<usize, LongPath>(windows(1, GetLongPathNameW as LongPath as usize))(short, long, size)
}

unsafe fn find_first(name: *const u16, data: *mut FindData) -> *mut c_void {
    std::mem::transmute::<usize, FindFirst>(windows(2, FindFirstFileW as FindFirst as usize))(name, data)
}

unsafe fn volume_path(file: *const u16, volume: *mut u16, size: u32) -> i32 {
    std::mem::transmute::<usize, VolumePath>(windows(3, GetVolumePathNameW as VolumePath as usize))(file, volume, size)
}

#[no_mangle]
pub unsafe extern "system" fn DllMain(_module: *mut c_void, reason: u32, _reserved: *mut c_void) -> i32 {
    const PROCESS_ATTACH: u32 = 1;
    if reason == PROCESS_ATTACH {
        take_places();
    }
    1
}

/// kernel32's versions of these functions only jump to the real ones, through its own
/// import table. The four entries there are changed, in this process alone. Where a
/// version of Windows has no such entry, nothing is changed.
unsafe fn take_places() {
    const PAGE_READWRITE: u32 = 4;
    let changes: [(&[u8], usize); 4] = [
        (b"GetFinalPathNameByHandleW\0", sidle_final_path as FinalPath as usize),
        (b"GetLongPathNameW\0", sidle_long_path as LongPath as usize),
        (b"FindFirstFileW\0", sidle_find_first as FindFirst as usize),
        (b"GetVolumePathNameW\0", sidle_volume_path as VolumePath as usize),
    ];
    let name: Vec<u16> = "kernel32.dll\0".encode_utf16().collect();
    let base = GetModuleHandleW(name.as_ptr()) as *const u8;
    if base.is_null() {
        return;
    }
    // The layout `pe.rs` describes, as loaded: addresses count from `base`.
    let number = |at: usize| base.add(at).cast::<u32>().read_unaligned() as usize;
    let imports = number(number(0x3c) + 24 + 112 + 8);
    if imports == 0 {
        return;
    }
    for entry in (0..).map(|i| imports + i * 20).take_while(|e| number(e + 12) != 0) {
        let (names, places) = (number(entry), number(entry + 16));
        if names == 0 {
            continue;
        }
        for i in 0.. {
            let name = base.add(names + i * 8).cast::<u64>().read_unaligned();
            if name == 0 {
                break;
            }
            if name >> 63 != 0 {
                continue;
            }
            let name = base.add(name as usize + 2);
            let Some(index) = changes.iter().position(|(n, _)| n.iter().enumerate().all(|(j, c)| *name.add(j) == *c)) else { continue };
            let place = base.add(places + i * 8) as *mut usize;
            let mut old = 0;
            if VirtualProtect(place.cast(), 8, PAGE_READWRITE, &mut old) == 0 {
                continue;
            }
            WINDOWS[index].store(place.read(), Ordering::Release);
            place.write_volatile(changes[index].1);
            VirtualProtect(place.cast(), 8, old, &mut old);
        }
    }
}

unsafe fn text<'a>(at: *const u16) -> &'a [u16] {
    let length = (0..).take_while(|i| *at.add(*i) != 0).count();
    std::slice::from_raw_parts(at, length)
}

/// Puts `found` in the caller's buffer the way Windows' path functions do: the length, or
/// the size needed when it does not fit.
unsafe fn give(found: &[u16], to: *mut u16, size: u32) -> u32 {
    SetLastError(0);
    if found.len() >= size as usize {
        return found.len() as u32 + 1;
    }
    std::ptr::copy_nonoverlapping(found.as_ptr(), to, found.len());
    *to.add(found.len()) = 0;
    found.len() as u32
}

#[no_mangle]
pub unsafe extern "system" fn sidle_final_path(file: *mut c_void, path: *mut u16, size: u32, flags: u32) -> u32 {
    if flags & VOLUME_NAME_MASK != 0 {
        return final_path(file, path, size, flags);
    }
    let mut name = vec![0u16; 32768];
    let length = final_path(file, name.as_mut_ptr(), name.len() as u32, flags | VOLUME_NAME_NT) as usize;
    let name = name.get(..length).filter(|n| !n.is_empty());
    // The job's own drives first: Windows would name the folder they start at.
    if let Some(found) = name.and_then(|n| with_drive(n, "SIDLE_JOB_DRIVES")) {
        return give(&found, path, size);
    }
    let length = final_path(file, path, size, flags);
    if length != 0 || GetLastError() != ACCESS_DENIED {
        return length;
    }
    match name.and_then(|n| with_drive(n, "SIDLE_DRIVES")) {
        Some(found) => give(&found, path, size),
        None => {
            SetLastError(ACCESS_DENIED);
            0
        }
    }
}

/// `\Device\HarddiskVolume3\a` as `\\?\C:\a`.
fn with_drive(name: &[u16], drives: &str) -> Option<Vec<u16>> {
    let drives: Vec<u16> = std::env::var_os(drives)?.encode_wide().collect();
    drives.split(|c| *c == b';' as u16).find_map(|entry| {
        let bar = entry.iter().position(|c| *c == b'|' as u16)?;
        let rest = name.strip_prefix(&entry[..bar])?;
        // The top of a drive is `C:\`.
        let rest = if rest.is_empty() { &[BACKSLASH][..] } else { rest };
        (rest[0] == BACKSLASH).then(|| r"\\?\".encode_utf16().chain(entry[bar + 1..].iter().copied()).chain(rest.iter().copied()).collect())
    })
}

/// A path whose folders may not be listed stays as it was written, which is as good a name.
#[no_mangle]
pub unsafe extern "system" fn sidle_long_path(short: *const u16, long: *mut u16, size: u32) -> u32 {
    let length = long_path(short, long, size);
    if length != 0 || GetLastError() != ACCESS_DENIED {
        return length;
    }
    // The buffer may be the path itself.
    give(&text(short).to_vec(), long, size)
}

/// `C:\` of a path that starts with it.
#[no_mangle]
pub unsafe extern "system" fn sidle_volume_path(file: *const u16, volume: *mut u16, size: u32) -> i32 {
    let found = volume_path(file, volume, size);
    if found != 0 || GetLastError() != ACCESS_DENIED {
        return found;
    }
    let path = text(file);
    let start = if path.starts_with(&[BACKSLASH, BACKSLASH, b'?' as u16, BACKSLASH]) { 4 } else { 0 };
    match path.get(start..start + 2) {
        Some([_, colon]) if *colon == b':' as u16 && size as usize > start + 3 => {
            let mut root = path[..start + 2].to_vec();
            root.push(BACKSLASH);
            give(&root, volume, size);
            1
        }
        _ => {
            SetLastError(ACCESS_DENIED);
            0
        }
    }
}

/// Looking up one folder by name lists the one above it. Refused that, the folder itself
/// still says what it is. A pattern is a real listing, and stays refused.
#[no_mangle]
pub unsafe extern "system" fn sidle_find_first(name: *const u16, data: *mut FindData) -> *mut c_void {
    let found = find_first(name, data);
    if found != INVALID_HANDLE || GetLastError() != ACCESS_DENIED {
        return found;
    }
    let refused = || {
        SetLastError(ACCESS_DENIED);
        INVALID_HANDLE
    };
    let path = text(name);
    let last = path.rsplit(|c| *c == BACKSLASH || *c == SLASH).next().unwrap_or_default();
    if last.is_empty() || last.len() >= 260 || last.iter().any(|c| *c == b'*' as u16 || *c == b'?' as u16) {
        return refused();
    }
    let mut about = [0u32; 9];
    if GetFileAttributesExW(name, 0, about.as_mut_ptr() as _) == 0 {
        if GetLastError() != ACCESS_DENIED {
            return INVALID_HANDLE;
        }
        // One that will not say even that is there: a missing one is "not found".
        about[0] = FILE_ATTRIBUTE_DIRECTORY;
    }
    // The caller closes a search, so it gets a real one, with a single result: this DLL.
    let (mut module, mut own) = (std::ptr::null_mut(), vec![0u16; 32768]);
    if GetModuleHandleExW(FROM_ADDRESS_UNCHANGED, sidle_find_first as *const c_void, &mut module) == 0
        || GetModuleFileNameW(module, own.as_mut_ptr(), own.len() as u32 - 1) == 0
    {
        return refused();
    }
    let search = find_first(own.as_ptr(), data);
    if search == INVALID_HANDLE {
        return refused();
    }
    let data = &mut *data;
    data.about = about;
    data.reserved = [0; 2];
    data.name = [0; 260];
    data.name[..last.len()].copy_from_slice(last);
    data.short_name = [0; 14];
    SetLastError(0);
    search
}
