//! A Node that can start other programs from inside a Windows job.
//!
//! Node reads a child's output through a named pipe. An AppContainer may only make pipes
//! under `\\.\pipe\LOCAL\`; libuv before 1.53 names them `\\?\pipe\uv\…`, takes the refusal
//! for a name in use, and tries the next name for ever. So `npm install`, Vite and Next
//! hang. No Node release has the corrected libuv yet (December 2026, nodejs/node#66374).
//!
//! The agent keeps its own copy of this PC's Node with that one name corrected, beside
//! stand-ins for `npm.cmd` and the like that start it, and jobs find that folder first on
//! their PATH. The installed Node is not touched. A Node that needs no correction is used
//! as it is.
//!
//! `job_node.cjs`, loaded before every Node program of a job, works around the other
//! refusal: asking which drive letter a file is under.
// shortcut: Node only; Electron and other programs with their own libuv still hang.

/// The name in libuv's sources, which `printf` fills in, and what goes in its place. The
/// new one is no longer, so it fits; the process id it drops only kept apart names that
/// each job now has to itself.
const NAMES: [(&[u8], &[u8]); 2] = [
    (br"\\?\pipe\uv\%llu-%lu", br"\\?\pipe\LOCAL\%llu"),
    (br"\\?\pipe\uv\%p-%lu", br"\\?\pipe\LOCAL\%p"),
];

/// `node` with its pipes named for an AppContainer; `None` when it has none to correct.
#[cfg_attr(not(windows), allow(dead_code))]
fn corrected(mut node: Vec<u8>) -> Option<Vec<u8>> {
    let mut found = false;
    for (old, new) in NAMES {
        // The whole string, up to its NUL.
        let whole = [old, b"\0"].concat();
        let mut from = 0;
        while let Some(at) = node[from..].windows(whole.len()).position(|w| w == whole).map(|i| i + from) {
            node[at..at + old.len()].fill(0);
            node[at..at + new.len()].copy_from_slice(new);
            from = at + whole.len();
            found = true;
        }
    }
    found.then_some(node)
}

#[cfg(windows)]
pub use imp::{folder, preload};

#[cfg(windows)]
mod imp {
    use std::collections::HashMap;
    use std::ffi::OsStr;
    use std::io;
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::time::SystemTime;

    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

    /// The folder to put first on a job's PATH, made on first use under `work_root` and
    /// kept for later jobs. `None` without Node, or with one that needs no correction.
    /// `share` lets jobs read a new folder.
    pub fn folder(work_root: &Path, path: &OsStr, share: impl Fn(&Path) -> io::Result<()>) -> Option<PathBuf> {
        static MADE: Mutex<Option<HashMap<(PathBuf, SystemTime), Option<PathBuf>>>> = Mutex::new(None);
        let found = std::env::split_paths(path).map(|d| d.join("node.exe")).find(|n| n.is_file())?;
        let key = (found.clone(), found.metadata().ok()?.modified().ok()?);
        let mut made = MADE.lock().unwrap();
        let made = made.get_or_insert_with(HashMap::new);
        if let Some(folder) = made.get(&key).filter(|f| f.as_ref().is_none_or(|f| f.join("node.exe").is_file())) {
            return folder.clone();
        }
        let folder = make(work_root, &found, share).unwrap_or_else(|e| {
            eprintln!("could not prepare Node for jobs: {e}");
            None
        });
        made.insert(key, folder.clone());
        folder
    }

    /// The script every Node program of a job loads first, written under `work_root`.
    // shortcut: a project script that sets NODE_OPTIONS itself goes without it.
    pub fn preload(work_root: &Path, share: impl Fn(&Path) -> io::Result<()>) -> io::Result<PathBuf> {
        static WRITING: Mutex<()> = Mutex::new(());
        let _writing = WRITING.lock().unwrap();
        let folder = work_root.join(".node-preload");
        let file = folder.join("job.cjs");
        let script = include_str!("job_node.cjs");
        if std::fs::read_to_string(&file).ok().as_deref() != Some(script) {
            std::fs::create_dir_all(&folder)?;
            share(&folder)?;
            std::fs::write(&file, script)?;
        }
        Ok(file)
    }

    fn make(work_root: &Path, found: &Path, share: impl Fn(&Path) -> io::Result<()>) -> io::Result<Option<PathBuf>> {
        // Version managers put a small program in Node's place; the real one knows its path.
        let out = std::process::Command::new(found).args(["-p", "process.execPath"]).current_dir(work_root).creation_flags(CREATE_NO_WINDOW).output()?;
        let real = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
        let real = if real.is_file() { real } else { found.to_path_buf() };
        let about = real.metadata()?;
        let changed = about.modified()?.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs();
        let folder = work_root.join(format!(".node-{:x}-{changed:x}", about.len()));
        if folder.join("node.exe").is_file() {
            return Ok(Some(folder));
        }
        let Some(node) = super::corrected(std::fs::read(&real)?) else { return Ok(None) };
        // Under another name until it is whole, so a job never finds half of it.
        let part = tempfile::Builder::new().prefix(".node-part-").tempdir_in(work_root)?;
        let copy = part.path().join("node.exe");
        std::fs::write(&copy, node)?;
        // The correction undoes the file's signature, and some PCs run signed programs only.
        let ran = std::process::Command::new(&copy).arg("-v").current_dir(work_root).creation_flags(CREATE_NO_WINDOW).output();
        if !ran.is_ok_and(|o| o.status.success()) {
            return Err(io::Error::other("this PC does not run the corrected copy"));
        }
        for (name, script) in crate::sandbox_windows::node_commands(real.parent().unwrap_or(work_root)) {
            let script = script.display().to_string().replace('%', "%%");
            std::fs::write(part.path().join(name), format!("@\"%~dp0node.exe\" \"{script}\" %*\r\n"))?;
        }
        share(part.path())?;
        // Copies of a Node that has since been updated. Windows does not rename a folder a
        // program runs from, so one still in use stays.
        for old in std::fs::read_dir(work_root)?.flatten().filter(|e| e.file_name().to_string_lossy().starts_with(".node-") && e.path().join("node.exe").is_file()) {
            let gone = part.path().with_extension("old");
            if old.path() != part.path() && std::fs::rename(old.path(), &gone).is_ok() {
                let _ = std::fs::remove_dir_all(&gone);
            }
        }
        let part = part.keep();
        if std::fs::rename(&part, &folder).is_err() {
            let _ = std::fs::remove_dir_all(&part);
        }
        Ok(folder.join("node.exe").is_file().then_some(folder))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_pipe_name_changes_and_the_size_stays() {
        let before = [&b"code\0"[..], br"\\?\pipe\uv\%llu-%lu", b"\0more\0", br"\\?\pipe\uv\%llu-%lu and text", b"\0"].concat();
        let after = corrected(before.clone()).unwrap();
        assert_eq!(after.len(), before.len());
        let want = [&b"code\0"[..], br"\\?\pipe\LOCAL\%llu", b"\0\0more\0", br"\\?\pipe\uv\%llu-%lu and text", b"\0"].concat();
        assert_eq!(after, want, "a longer string that only starts the same is left alone");
        assert!(corrected([br"\\?\pipe\uv\%p-%lu".as_slice(), b"\0"].concat()).unwrap().starts_with(br"\\?\pipe\LOCAL\%p"));
        assert_eq!(corrected(br"\\?\pipe\%suv\%llu-%lu".to_vec()), None, "a corrected libuv");
        for (old, new) in NAMES {
            assert!(new.len() <= old.len());
        }
    }
}
