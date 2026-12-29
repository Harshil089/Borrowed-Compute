//! Points functions a Windows program imports at another DLL.
//!
//! A program's import table lists, for each DLL, the functions it wants and where to put
//! their addresses. This adds a table entry for the new DLL, after the others, that fills
//! the same place again, so the program's own code calls the new function without being
//! changed. The table moves to a new section at the end of the file to have room.

const SECTION: usize = 40;
const DESCRIPTOR: usize = 20;
/// Entries of the optional header's data directory, for 64-bit programs.
const DIRECTORIES: usize = 112;
const IMPORTS: usize = 1;
const SIGNATURE: usize = 4;
const BOUND_IMPORTS: usize = 11;

fn u16_at(file: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(file.get(at..at + 2)?.try_into().ok()?) as usize)
}

fn u32_at(file: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(file.get(at..at + 4)?.try_into().ok()?) as usize)
}

fn put(file: &mut [u8], at: usize, value: usize) {
    file[at..at + 4].copy_from_slice(&(value as u32).to_le_bytes());
}

fn name_at(file: &[u8], at: usize) -> Option<&[u8]> {
    file.get(at..)?.split(|b| *b == 0).next()
}

/// `file` with each function of `changes` it imports taken from `dll` instead, under the
/// name given beside it. `None` when it is not a 64-bit program, imports none of them, or
/// has no room for one more section.
pub fn redirect(file: &[u8], dll: &str, changes: &[(&str, &str)]) -> Option<Vec<u8>> {
    let pe = u32_at(file, 0x3c)?;
    if file.get(..2)? != b"MZ" || file.get(pe..pe + 4)? != b"PE\0\0" || u16_at(file, pe + 24)? != 0x20b {
        return None;
    }
    let count = u16_at(file, pe + 6)?;
    let optional = pe + 24;
    let sections = optional + u16_at(file, pe + 20)?;
    let directory = |index: usize| optional + DIRECTORIES + index * 8;
    let section = |i: usize| -> Option<[usize; 4]> {
        let at = sections + i * SECTION;
        Some([u32_at(file, at + 8)?, u32_at(file, at + 12)?, u32_at(file, at + 16)?, u32_at(file, at + 20)?])
    };
    // Where in the file an address of the loaded program is.
    let offset = |address: usize| (0..count).find_map(|i| {
        let [_, start, size, raw] = section(i)?;
        (address >= start && address < start + size).then(|| address - start + raw)
    });

    let table = offset(u32_at(file, directory(IMPORTS))?)?;
    let mut entries = 0;
    let mut places = Vec::new();
    loop {
        let at = table + entries * DESCRIPTOR;
        let (names, name, addresses) = (u32_at(file, at)?, u32_at(file, at + 12)?, u32_at(file, at + 16)?);
        if name == 0 {
            break;
        }
        entries += 1;
        let mut thunk = offset(if names != 0 { names } else { addresses })?;
        for i in 0.. {
            let (low, high) = (u32_at(file, thunk)?, u32_at(file, thunk + 4)?);
            if (low, high) == (0, 0) {
                break;
            }
            // The top bit marks an import by number. A name follows a two-byte hint.
            if high >> 31 == 0 {
                let name = name_at(file, offset(low)? + 2)?;
                if let Some((_, export)) = changes.iter().find(|(function, _)| function.as_bytes() == name) {
                    places.push((addresses + i * 8, *export));
                }
            }
            thunk += 8;
        }
    }
    if places.is_empty() {
        return None;
    }

    let align = |n: usize, to: usize| n.div_ceil(to) * to;
    let (section_step, file_step) = (u32_at(file, optional + 32)?, u32_at(file, optional + 36)?);
    let header = sections + count * SECTION;
    let headers = u32_at(file, optional + 60)?;
    if section_step == 0 || file_step == 0 || header + SECTION > headers || file.get(header..header + SECTION)?.iter().any(|b| *b != 0) {
        return None;
    }
    let mut end = 0;
    for i in 0..count {
        let [size, start, raw, _] = section(i)?;
        end = end.max(start + size.max(raw));
    }
    let start = align(end, section_step);

    // The old entries, one per place, an empty one; then what the new ones refer to.
    let mut added = file.get(table..table + entries * DESCRIPTOR)?.to_vec();
    let after = added.len() + (places.len() + 1) * DESCRIPTOR;
    let thunks = align(after, 8);
    let names = thunks + places.len() * 16;
    let (mut lists, mut texts) = (Vec::new(), dll.as_bytes().to_vec());
    texts.push(0);
    for (i, (place, export)) in places.iter().enumerate() {
        for value in [start + thunks + i * 16, 0, 0, start + names, *place] {
            added.extend((value as u32).to_le_bytes());
        }
        texts.resize(align(texts.len(), 2), 0);
        lists.extend(((start + names + texts.len()) as u64).to_le_bytes());
        lists.extend([0; 8]);
        texts.extend([0, 0]);
        texts.extend(export.as_bytes());
        texts.push(0);
    }
    added.resize(thunks, 0);
    added.extend(lists);
    added.extend(texts);

    let mut out = file.to_vec();
    out.resize(align(file.len(), file_step), 0);
    let raw = out.len();
    let size = added.len();
    out.extend(added);
    out.resize(align(out.len(), file_step), 0);
    out[header..header + 8].copy_from_slice(b".sidle\0\0");
    let on_disk = out.len() - raw;
    for (at, value) in [(8, size), (12, start), (16, on_disk), (20, raw), (36, 0x4000_0040)] {
        put(&mut out, header + at, value);
    }
    out[pe + 6..pe + 8].copy_from_slice(&(count as u16 + 1).to_le_bytes());
    put(&mut out, optional + 56, align(start + size, section_step));
    put(&mut out, directory(IMPORTS), start);
    put(&mut out, directory(IMPORTS) + 4, (entries + places.len() + 1) * DESCRIPTOR);
    // The signature no longer holds, and addresses bound ahead of time are for the old table.
    for index in [SIGNATURE, BOUND_IMPORTS] {
        put(&mut out, directory(index), 0);
        put(&mut out, directory(index) + 4, 0);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_programs_that_import_it_change() {
        assert!(redirect(b"not a program", "a.dll", &[("F", "f")]).is_none());
        assert!(redirect(&[], "a.dll", &[("F", "f")]).is_none());
    }

    /// This test program asks for a file's path itself, so it is a real one to change.
    #[cfg(windows)]
    #[test]
    fn a_redirected_program_still_runs() {
        let dir = tempfile::tempdir().unwrap();
        let own = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        let changed = redirect(&own, crate::tools::PATH_DLL, &crate::tools::PATH_FUNCTIONS).expect("imports them");
        assert!(redirect(&changed, "a.dll", &[("GetFinalPathNameByHandleW", "f")]).is_some(), "still a well-formed program");
        std::fs::write(dir.path().join("t.exe"), changed).unwrap();
        let run = || std::process::Command::new(dir.path().join("t.exe")).args(["--list", "pe::"]).env("PATH", "").output().unwrap();
        assert!(!run().status.success(), "it needs the DLL now");
        std::fs::write(dir.path().join(crate::tools::PATH_DLL), crate::tools::PATH_DLL_BYTES).unwrap();
        let out = run();
        assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("a_redirected_program"), "{out:?}");
    }
}
