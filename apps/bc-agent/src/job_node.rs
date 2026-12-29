//! A Node that can start other programs from inside a Windows job.
//!
//! Node reads a child's output through a named pipe. An AppContainer may only make pipes
//! under `\\.\pipe\LOCAL\`; libuv before 1.53 names them `\\?\pipe\uv\…`, takes the refusal
//! for a name in use, and tries the next name for ever. So `npm install`, Vite and Next
//! hang. No Node release has the corrected libuv yet (December 2026, nodejs/node#66374).
//!
//! The agent keeps its own copy of this PC's Node and npm, with that one name corrected
//! where it needs to be, and jobs find that folder first on their PATH. The installed Node
//! is not touched, and since jobs never open its folder, one that only an administrator
//! could open to them works as well.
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
pub use imp::{folder, installed, preload};

#[cfg(windows)]
mod imp {
    use std::collections::HashMap;
    use std::ffi::{OsStr, OsString};
    use std::io;
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::time::SystemTime;

    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

    use crate::tools::{PATH_DLL, PATH_DLL_BYTES, PATH_FUNCTIONS};

    /// The folder to put first on a job's PATH, made on first use under `root` and
    /// kept for later jobs, or why there is none, for the person running the job. `share`
    /// lets jobs read a new folder.
    pub fn folder(root: &Path, path: &OsStr, share: impl Fn(&Path) -> io::Result<()>) -> Result<PathBuf, String> {
        static MADE: Mutex<Option<HashMap<(PathBuf, SystemTime), PathBuf>>> = Mutex::new(None);
        let found = std::env::split_paths(path).map(|d| d.join("node.exe")).find(|n| n.is_file());
        let found = found.ok_or("Node.js is not installed on this computer.")?;
        let failed = |e: io::Error| format!("Node.js at {} could not be prepared for jobs: {e}.", found.display());
        let key = (found.clone(), found.metadata().and_then(|m| m.modified()).map_err(failed)?);
        let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
        let made = made.get_or_insert_with(HashMap::new);
        if let Some(folder) = made.get(&key).filter(|f| f.join("node.exe").is_file()) {
            return Ok(folder.clone());
        }
        let started = std::time::Instant::now();
        let folder = std::fs::create_dir_all(root).and_then(|()| make(root, &found, share)).map_err(failed)?;
        eprintln!("Node at {} is ready for jobs, after {:.1?}", found.display(), started.elapsed());
        made.insert(key, folder.clone());
        Ok(folder)
    }

    /// Where Node's installers and version managers put it, for one that is not on the PATH:
    /// some set it only in a terminal of their own. The newest of several versions.
    pub fn installed(variable: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
        const PLACES: [(&str, &str); 17] = [
            ("NVM_SYMLINK", ""),
            ("ProgramFiles", "nodejs"),
            ("LOCALAPPDATA", r"Programs\nodejs"),
            ("SystemDrive", r"\nvm4w\nodejs"),
            ("SystemDrive", r"\nodejs"),
            ("NVM_HOME", "v*"),
            ("LOCALAPPDATA", r"nvm\v*"),
            ("APPDATA", r"nvm\v*"),
            ("FNM_DIR", r"node-versions\v*\installation"),
            ("APPDATA", r"fnm\node-versions\v*\installation"),
            ("LOCALAPPDATA", r"fnm\node-versions\v*\installation"),
            ("VOLTA_HOME", r"tools\image\node\*"),
            ("LOCALAPPDATA", r"Volta\tools\image\node\*"),
            ("LOCALAPPDATA", r"nvs\default"),
            ("USERPROFILE", r"scoop\apps\nodejs*\current"),
            ("LOCALAPPDATA", r"Microsoft\WinGet\Packages\OpenJS.NodeJS*\node-v*"),
            ("ProgramFiles(x86)", "nodejs"),
        ];
        PLACES.iter().find_map(|(base, below)| {
            let mut dirs = vec![PathBuf::from(variable(base)?)];
            // A drive such as `C:` needs its backslash to be a folder.
            if let Some(below) = below.strip_prefix('\\') {
                let mut root = dirs[0].clone().into_os_string();
                root.push("\\");
                dirs = super::matching(PathBuf::from(root), below);
            } else if !below.is_empty() {
                dirs = super::matching(dirs.remove(0), below);
            }
            dirs.into_iter().find(|d| d.join("node.exe").is_file())
        })
    }

    /// The script every Node program of a job loads first, written under `root`.
    // shortcut: a project script that sets NODE_OPTIONS itself goes without it.
    pub fn preload(root: &Path, share: impl Fn(&Path) -> io::Result<()>) -> io::Result<PathBuf> {
        static WRITING: Mutex<()> = Mutex::new(());
        let _writing = WRITING.lock().unwrap();
        let folder = root.join(".node-preload");
        let file = folder.join("job.cjs");
        let script = include_str!("job_node.cjs");
        if std::fs::read_to_string(&file).ok().as_deref() != Some(script) {
            std::fs::create_dir_all(&folder)?;
            share(&folder)?;
            std::fs::write(&file, script)?;
        }
        Ok(file)
    }

    fn make(root: &Path, found: &Path, share: impl Fn(&Path) -> io::Result<()>) -> io::Result<PathBuf> {
        // Version managers put a small program in Node's place; the real one knows its path.
        let out = std::process::Command::new(found).args(["-p", "process.execPath"]).current_dir(root).creation_flags(CREATE_NO_WINDOW).output()?;
        let real = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
        let real = if real.is_file() { real } else { found.to_path_buf() };
        let about = real.metadata()?;
        let changed = about.modified()?.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs();
        let folder = root.join(format!(".node-{:x}-{changed:x}-path", about.len()));
        if folder.join("node.exe").is_file() {
            return Ok(folder);
        }
        let node = std::fs::read(&real)?;
        let node = super::corrected(node.clone()).unwrap_or(node);
        // Loads the DLL, which then answers for the native modules of a project as well.
        let node = crate::pe::redirect(&node, PATH_DLL, &PATH_FUNCTIONS).unwrap_or(node);
        // Under another name until it is whole, so a job never finds half of it.
        let part = tempfile::Builder::new().prefix(".node-part-").tempdir_in(root)?;
        // Before it has files, which then take this over; afterwards means one by one.
        share(part.path())?;
        let copy = part.path().join("node.exe");
        std::fs::write(&copy, node)?;
        std::fs::write(part.path().join(PATH_DLL), PATH_DLL_BYTES)?;
        // The correction undoes the file's signature, and some PCs run signed programs only.
        let ran = std::process::Command::new(&copy).arg("-v").current_dir(root).creation_flags(CREATE_NO_WINDOW).output();
        if !ran.is_ok_and(|o| o.status.success()) {
            return Err(io::Error::other("this computer refused to run Sidle's copy of it"));
        }
        let home = real.parent().unwrap_or(root);
        for package in ["npm", "corepack"] {
            let below = Path::new("node_modules").join(package);
            if home.join(&below).is_dir() {
                copy_folder(&home.join(&below), &part.path().join(&below))?;
            }
        }
        for (name, script) in crate::sandbox_windows::node_commands(home) {
            // The copied packages' scripts are beside the stand-in; others stay where they are.
            let beside = script.strip_prefix(home).ok().filter(|s| part.path().join(s).is_file());
            let script = match beside {
                Some(script) => format!("%~dp0{}", script.display()),
                None => script.display().to_string().replace('%', "%%"),
            };
            std::fs::write(part.path().join(name), format!("@\"%~dp0node.exe\" \"{script}\" %*\r\n"))?;
        }
        // Copies of a Node that has since been updated. Windows does not rename a folder a
        // program runs from, so one still in use stays.
        for old in std::fs::read_dir(root)?.flatten().filter(|e| e.file_name().to_string_lossy().starts_with(".node-") && e.path().join("node.exe").is_file()) {
            let gone = part.path().with_extension("old");
            if old.path() != part.path() && std::fs::rename(old.path(), &gone).is_ok() {
                let _ = std::fs::remove_dir_all(&gone);
            }
        }
        let part = part.keep();
        if std::fs::rename(&part, &folder).is_err() {
            let _ = std::fs::remove_dir_all(&part);
        }
        match folder.join("node.exe").is_file() {
            true => Ok(folder),
            false => Err(io::Error::other("its copy could not be put in place")),
        }
    }

    fn copy_folder(from: &Path, to: &Path) -> io::Result<()> {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            // npm's manual: a third of its files, and no command but `npm help` reads it.
            if from.ends_with("npm") && ["docs", "man"].iter().any(|n| entry.file_name() == *n) {
                continue;
            }
            let to = to.join(entry.file_name());
            match entry.path().is_dir() {
                true => copy_folder(&entry.path(), &to)?,
                false => std::fs::write(to, std::fs::read(entry.path())?)?,
            }
        }
        Ok(())
    }
}

/// The folders under `base` that `below` names, where a part ending in or holding one `*`
/// stands for any name, highest version first.
#[cfg_attr(not(windows), allow(dead_code))]
fn matching(base: std::path::PathBuf, below: &str) -> Vec<std::path::PathBuf> {
    let version = |p: &std::path::PathBuf| -> Vec<u64> {
        let name = p.to_string_lossy().into_owned();
        name.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok()).collect()
    };
    let mut found = vec![base];
    for part in below.split('\\') {
        found = match part.split_once('*') {
            None => found.into_iter().map(|d| d.join(part)).collect(),
            Some((start, end)) => {
                let inside = found.iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten();
                let named = |n: &str| n.len() >= start.len() + end.len() && n.starts_with(start) && n.ends_with(end);
                inside.filter(|e| named(&e.file_name().to_string_lossy())).map(|e| e.path()).collect()
            }
        };
    }
    found.sort_by_key(|p| std::cmp::Reverse(version(p)));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_of_several_versions_comes_first() {
        let dir = tempfile::tempdir().unwrap();
        for version in ["v9.9.0", "v22.24.0", "v22.3.1", "other"] {
            std::fs::create_dir_all(dir.path().join("fnm").join(version).join("installation")).unwrap();
        }
        let found = matching(dir.path().to_path_buf(), r"fnm\v*\installation");
        let names: Vec<_> = found.iter().map(|p| p.parent().unwrap().file_name().unwrap().to_str().unwrap()).collect();
        assert_eq!(names, ["v22.24.0", "v22.3.1", "v9.9.0"]);
        assert!(matching(dir.path().to_path_buf(), r"nvm\v*").is_empty());
    }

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
