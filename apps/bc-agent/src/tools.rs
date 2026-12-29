//! Languages a borrowed Windows PC does not have, or has in a form no job can use.
//!
//! Before a job starts, each language its command names is tried the way the job will use
//! it: inside the sandbox, on a small project ([`Tool::check`]). If that fails, the agent
//! downloads the language's portable build from its publisher into `%LOCALAPPDATA%\sidle-tools`,
//! once, and puts it first on the job's PATH. Versions and SHA-256 sums are fixed here, so
//! a job decides only which language is needed, never what is downloaded. Nothing is
//! installed on the PC itself, and no administrator is asked.
//!
//! Node that is already on the PC is not tried: `job_node.rs` makes any Node usable.
// shortcut: only languages the command itself names; a build that starts another language
// from inside (node-gyp calling Python) still needs it on the PC.

/// The DLL `pe.rs` points the fetched programs at (`job_path.rs`).
#[cfg(windows)]
pub const PATH_DLL: &str = "sidle-path.dll";
#[cfg(windows)]
pub const PATH_DLL_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/sidle-path.dll"));

/// What it answers in place of Windows, and under which name.
#[cfg(windows)]
pub const PATH_FUNCTIONS: [(&str, &str); 4] = [
    ("GetFinalPathNameByHandleW", "sidle_final_path"),
    ("GetLongPathNameW", "sidle_long_path"),
    ("FindFirstFileW", "sidle_find_first"),
    ("GetVolumePathNameW", "sidle_volume_path"),
];

/// One archive of a tool.
struct Part {
    url: &'static str,
    sha256: &'static str,
    /// Folders at the front of every path in the archive to leave out.
    strip: u32,
    /// The only folder of the archive to unpack; "" for all of it.
    only: &'static str,
    /// The folder of the tool it goes in.
    to: &'static str,
}

pub struct Tool {
    pub name: &'static str,
    version: &'static str,
    /// Megabytes to download.
    size: u32,
    /// The commands it provides, by which a job asks for it.
    words: &'static [&'static str],
    /// Another tool it cannot work without.
    needs: Option<&'static Tool>,
    parts: &'static [Part],
    /// Folders with its programs, for the PATH.
    bin: &'static [&'static str],
    /// Its programs ask for files' paths, and must get an answer (`pe.rs`).
    paths: bool,
    /// `{}` stands for the tool's folder.
    env: &'static [(&'static str, &'static str)],
    /// Files written into the tool's folder.
    scripts: &'static [(&'static str, &'static str)],
    /// A command that works only where a job can really use the tool, and its files.
    check: &'static str,
    check_files: &'static [(&'static str, &'static str)],
}

const fn part(url: &'static str, sha256: &'static str, strip: u32, to: &'static str) -> Part {
    Part { url, sha256, strip, only: "", to }
}

static NODE: Tool = Tool {
    name: "Node.js",
    version: "24.24.0",
    size: 35,
    words: &["node", "npm", "npx", "pnpm", "yarn", "bun", "corepack"],
    needs: None,
    parts: &[part("https://nodejs.org/dist/v24.24.0/node-v24.24.0-win-x64.zip", "97cde0e6f2bfc44422cdb37ea507ca06f257b8bd70852ee532d44684e46561fc", 1, "")],
    bin: &[""],
    paths: false,
    env: &[],
    scripts: &[],
    check: "",
    check_files: &[],
};

// 3.13: packages have ready-made wheels for it, which the newest Python often lacks.
static PYTHON: Tool = Tool {
    name: "Python",
    version: "3.13.17",
    size: 14,
    words: &["python", "python3", "py", "pip", "pip3"],
    needs: None,
    // The full Python that python.org publishes for tools, as a NuGet package.
    parts: &[Part { url: "https://www.nuget.org/api/v2/package/python/3.13.17", sha256: "dce409744b088f94c6e37ba41f8100c384c27e029e843237364c602d30d475e5", strip: 1, only: "tools", to: "" }],
    bin: &[""],
    paths: true,
    env: &[],
    scripts: &[
        // Python 3.13 makes temporary folders only their owner may open, which leaves out
        // the job that made them. `site` runs this in every virtualenv too.
        ("Lib/sitecustomize.py", "import os\n\n_mkdir = os.mkdir\n\n\ndef mkdir(path, mode=0o777, **more):\n    return _mkdir(path, 0o777 if mode == 0o700 else mode, **more)\n\n\nos.mkdir = mkdir\n"),
        // The launcher's `-3.12` asks for a version there is no second one of here.
        ("py.cmd", "@\"%~dp0python.exe\" \"%~dp0py-launcher.py\" %*\r\n"),
        ("py-launcher.py", "import subprocess, sys\n\nargs = sys.argv[1:]\nsys.exit(subprocess.call([sys.executable, *(args[1:] if args and args[0].startswith('-3') else args)]))\n"),
        ("python3.cmd", "@\"%~dp0python.exe\" %*\r\n"),
        ("pip.cmd", "@\"%~dp0python.exe\" -m pip %*\r\n"),
        ("pip3.cmd", "@\"%~dp0python.exe\" -m pip %*\r\n"),
    ],
    check: "python -m venv v && v\\Scripts\\python -c \"import ssl, pip\"",
    check_files: &[],
};

static GO: Tool = Tool {
    name: "Go",
    version: "1.27.5",
    size: 75,
    words: &["go", "gofmt"],
    needs: None,
    parts: &[part("https://go.dev/dl/go1.27.5.windows-amd64.zip", "d32fac0b088b92c35df5c230fd5e8a71f3b68c5196c5c53dd349cbcb989e1847", 1, "")],
    bin: &["bin"],
    paths: false,
    env: &[("GOROOT", "{}")],
    scripts: &[],
    check: "go run .",
    check_files: &[("go.mod", "module check\n\ngo 1.18\n"), ("main.go", "package main\n\nfunc main() {}\n")],
};

static CPP: Tool = Tool {
    name: "C and C++",
    version: "1",
    size: 235,
    words: &["cmake", "ctest", "cpack", "ninja", "gcc", "g++", "cc", "c++", "clang", "clang++"],
    needs: None,
    parts: &[
        part("https://github.com/Kitware/CMake/releases/download/v4.5.2/cmake-4.5.2-windows-x86_64.zip", "146cb18047db605762c0ac1297fc52236d6d03ac0b866a40bbd680534d96d01d", 1, "cmake"),
        part("https://github.com/mstorsjo/llvm-mingw/releases/download/20261215/llvm-mingw-20261215-ucrt-x86_64.zip", "3a8a99a53ba23f48e8f9c41214e3170a97aeb1b0b7d9dd2eb4e2c514669a2797", 1, "llvm"),
        part("https://github.com/ninja-build/ninja/releases/download/v1.13.2/ninja-win.zip", "07fc8261b42b20e71d1720b39068c2e14ffcee6396b76fb7a795fb460b78dc65", 0, "ninja"),
    ],
    bin: &["cmake/bin", "llvm/bin", "ninja"],
    paths: true,
    env: &[("CMAKE_GENERATOR", "Ninja")],
    scripts: &[],
    check: "cmake -S . -B b && cmake --build b",
    check_files: &[("CMakeLists.txt", "cmake_minimum_required(VERSION 3.10)\nproject(check C)\nadd_executable(check a.c)\n"), ("a.c", "int main(void) { return 0; }\n")],
};

// Built with and for the compiler above, so it links without Visual Studio, and packages
// with C code of their own build too.
static RUST: Tool = Tool {
    name: "Rust",
    version: "1.101.0",
    size: 199,
    words: &["cargo", "rustc"],
    needs: Some(&CPP),
    parts: &[
        part("https://static.rust-lang.org/dist/2026-12-24/rustc-1.101.0-x86_64-pc-windows-gnullvm.tar.gz", "1c21936fcec2dc090aa64185af2e30a0ad072313e335a8ab94285ecfe80a5018", 2, ""),
        part("https://static.rust-lang.org/dist/2026-12-24/cargo-1.101.0-x86_64-pc-windows-gnullvm.tar.gz", "a4ac82ed4aff6ea4deac6cb4cae304ef1b3b188caf9a797dafafe0b100e13541", 2, ""),
        part("https://static.rust-lang.org/dist/2026-12-24/rust-std-1.101.0-x86_64-pc-windows-gnullvm.tar.gz", "ad3dfa69245565ee7e096ee442a14b3154ba7c427e3b7de99f5f5de585ca2b60", 2, ""),
    ],
    bin: &["bin"],
    paths: true,
    env: &[],
    scripts: &[],
    // Unpacking a package and linking a program are what a job cannot always do.
    check: "cargo run -q",
    check_files: &[("Cargo.toml", "[package]\nname = \"check\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nitoa = \"1\"\n"), ("src/main.rs", "fn main() {}\n")],
};

static JAVA: Tool = Tool {
    name: "Java",
    version: "21.0.13",
    size: 340,
    words: &["java", "javac", "mvn", "gradle", "gradlew", "gradlew.bat"],
    needs: None,
    parts: &[
        part("https://github.com/adoptium/temurin21-binaries/releases/download/jdk-21.0.13.1%2B2/OpenJDK21U-jdk_x64_windows_hotspot_21.0.13.1_2.zip", "bbebea1469996b276683c9299c227b294f85c847039c82633218186a4ad4fbf2", 1, "jdk"),
        part("https://dlcdn.apache.org/maven/maven-3/3.10.3/binaries/apache-maven-3.10.3-bin.zip", "2de8fb0ea3128cf57d070602a2aa05821647943e1e09bd36f29eb1f7b2bd935d", 1, "maven"),
        part("https://services.gradle.org/distributions/gradle-9.9.4-bin.zip", "b2e9488498a2495d12f499d55c9a16fc48b1961ef051d384e13276e333de9f9b", 1, "gradle"),
    ],
    bin: &["jdk/bin", "maven/bin", "gradle/bin"],
    paths: true,
    // Gradle watches folders in a way a job may not; without it, it reads them again. Maven
    // looks for its project in the folders above, which a job may not open.
    env: &[("JAVA_HOME", "{}/jdk"), ("GRADLE_OPTS", "-Dorg.gradle.vfs.watch=false"), ("MAVEN_BASEDIR", ".")],
    scripts: &[],
    check: "java A.java",
    check_files: &[("A.java", "class A { public static void main(String[] a) throws Exception { java.nio.file.Path.of(\".\").toRealPath(); } }\n")],
};

static DOTNET: Tool = Tool {
    name: ".NET",
    version: "10.0.405",
    size: 290,
    words: &["dotnet"],
    needs: None,
    parts: &[part("https://builds.dotnet.microsoft.com/dotnet/Sdk/10.0.405/dotnet-sdk-10.0.405-win-x64.zip", "d88229e853e254122027af63a802d62bbc70e3e83779b1a7adfebb00def9c794", 0, "")],
    bin: &[""],
    paths: false,
    // Projects written for an older .NET run on this one.
    env: &[("DOTNET_ROOT", "{}"), ("DOTNET_ROLL_FORWARD", "Major"), ("DOTNET_NOLOGO", "1")],
    scripts: &[],
    check: "dotnet --version",
    check_files: &[],
};

static TOOLS: [&Tool; 7] = [&NODE, &PYTHON, &GO, &CPP, &RUST, &JAVA, &DOTNET];

/// The words of a command, a shell script's too, without folders or endings.
fn words(argv: &[String]) -> impl Iterator<Item = &str> {
    argv.iter()
        .flat_map(|a| a.split(|c: char| c.is_whitespace() || "&|;\"()".contains(c)))
        .filter(|w| !w.is_empty())
        .map(|w| w.trim_start_matches("./").trim_start_matches(".\\"))
        .map(|w| w.strip_suffix(".cmd").or(w.strip_suffix(".exe")).unwrap_or(w))
}

/// The tools a command names, each after the one it needs.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn wanted(argv: &[String]) -> Vec<&'static Tool> {
    TOOLS.into_iter().filter(|t| words(argv).any(|w| t.words.contains(&w))).collect()
}

#[cfg(windows)]
pub use imp::{bring, root, Brought};

#[cfg(windows)]
mod imp {
    use std::collections::HashMap;
    use std::ffi::{OsStr, OsString};
    use std::io::Write;
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use anyhow::{bail, Context, Result};
    use sha2::{Digest, Sha256};
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

    use super::{Part, Tool, PATH_DLL, PATH_DLL_BYTES, PATH_FUNCTIONS};
    use crate::sandbox_windows::{open_for_jobs, spawn, wait, Confinement};

    /// What a job gets for its tools: folders to put first on its PATH, and variables.
    #[derive(Default)]
    pub struct Brought {
        pub path: Vec<PathBuf>,
        pub env: Vec<(OsString, OsString)>,
    }

    /// Makes every tool `argv` names usable for a job whose PATH is `path`, telling the
    /// person who sent it through `say` when that takes a download. One that cannot be
    /// fetched is told and left out: the job then fails with its own message.
    pub async fn bring(work_root: &Path, argv: &[String], path: &OsStr, env: &[(OsString, OsString)], say: &tokio::sync::mpsc::UnboundedSender<String>) -> Brought {
        let mut brought = Brought::default();
        for tool in super::wanted(argv) {
            if usable(tool, argv, work_root, path, env).await {
                continue;
            }
            for tool in tool.needs.into_iter().chain([tool]) {
                match fetch(tool, say).await {
                    Ok(folder) => {
                        let inside = |sub: &str| if sub.is_empty() { folder.clone() } else { folder.join(sub.replace('/', "\\")) };
                        brought.path.extend(tool.bin.iter().map(|b| inside(b)));
                        let home = folder.display().to_string();
                        brought.env.extend(tool.env.iter().map(|(k, v)| (OsString::from(k), v.replace("{}", &home).replace('/', "\\").into())));
                    }
                    Err(e) => {
                        eprintln!("fetching {}: {e:#}", tool.name);
                        let _ = say.send(format!("{} could not be downloaded to this computer: {e:#}.", tool.name));
                    }
                }
            }
        }
        brought
    }

    /// Whether the PC's own copy works in a job. Asked once for each copy found.
    async fn usable(tool: &'static Tool, argv: &[String], work_root: &Path, path: &OsStr, env: &[(OsString, OsString)]) -> bool {
        type Known = tokio::sync::Mutex<Option<HashMap<PathBuf, bool>>>;
        static KNOWN: Known = Known::const_new(None);
        let find = |program: &str| std::env::split_paths(path).flat_map(|d| [d.join(format!("{program}.exe")), d.join(format!("{program}.cmd"))]).find(|p| p.is_file());
        let Some(found) = find(tool.words[0]) else { return false };
        if tool.check.is_empty() {
            return true;
        }
        // A PC with Java but no Maven, say. The Gradle wrapper is the project's own file.
        if super::words(argv).any(|w| tool.words.contains(&w) && !w.starts_with("gradlew") && find(w).is_none()) {
            return false;
        }
        let mut known = KNOWN.lock().await;
        let known = known.get_or_insert_with(HashMap::new);
        if let Some(works) = known.get(&found) {
            return *works;
        }
        let (work_root, env) = (work_root.to_path_buf(), env.to_vec());
        let works = tokio::task::spawn_blocking(move || check(tool, &work_root, env)).await.is_ok_and(|r| r.is_ok_and(|ok| ok));
        eprintln!("{} at {} {} in jobs", tool.name, found.display(), if works { "works" } else { "does not work" });
        known.insert(found, works);
        works
    }

    fn check(tool: &Tool, work_root: &Path, env: Vec<(OsString, OsString)>) -> Result<bool> {
        std::fs::create_dir_all(work_root)?;
        let workspace = tempfile::Builder::new().prefix("check-").tempdir_in(work_root)?;
        let project = workspace.path().join("project");
        std::fs::create_dir_all(workspace.path().join("cache").join("tmp"))?;
        std::fs::create_dir_all(&project)?;
        for (name, text) in tool.check_files {
            let file = project.join(name);
            std::fs::create_dir_all(file.parent().context("no folder")?)?;
            std::fs::write(file, text)?;
        }
        let mut all = env;
        all.extend(crate::runner::isolated_env(&workspace.path().join("cache")).into_iter().map(|(k, v)| (k.into(), v)));
        let cmd = std::env::var_os("ComSpec").unwrap_or_else(|| "C:\\Windows\\System32\\cmd.exe".into());
        let args = ["/d", "/c", tool.check].map(String::from);
        let started = spawn(Path::new(&cmd), &args, &project, &all, workspace.path(), Confinement::for_job(false))?;
        // Its output is read away, or a full pipe would hold it up.
        for mut output in [started.stdout, started.stderr] {
            std::thread::spawn(move || std::io::copy(&mut output, &mut std::io::sink()));
        }
        let (process, group) = (started.process, started.group);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(wait(&process)));
        let ended = rx.recv_timeout(Duration::from_secs(90));
        drop(group);
        Ok(matches!(ended, Ok(Ok(0))))
    }

    /// Where Sidle keeps what it fetches and makes for jobs, readable by every job.
    pub fn root() -> std::io::Result<PathBuf> {
        let local = std::env::var_os("LOCALAPPDATA").ok_or_else(|| std::io::Error::other("no LOCALAPPDATA"))?;
        let root = PathBuf::from(local).join("sidle-tools");
        if !root.is_dir() {
            std::fs::create_dir_all(&root)?;
            // Before it has files, which then take this over.
            open_for_jobs(&root)?;
        }
        Ok(root)
    }

    /// The folder with `tool`, downloaded the first time.
    async fn fetch(tool: &'static Tool, say: &tokio::sync::mpsc::UnboundedSender<String>) -> Result<PathBuf> {
        // One at a time: two jobs that need the same language wait for one download.
        static FETCHING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let _held = FETCHING.lock().await;
        let root = root()?;
        let name = format!("{}-{}", tool.words[0], tool.version);
        let folder = root.join(&name);
        let ready = folder.join(".ready");
        if ready.is_file() {
            return Ok(folder);
        }
        let _ = say.send(format!("{} is not ready on this computer. Downloading {} once ({} MB)…", tool.name, tool.version, tool.size));
        let part = tempfile::Builder::new().prefix(".part-").tempdir_in(&root)?;
        for (i, p) in tool.parts.iter().enumerate() {
            let archive = part.path().join(format!("{i}.archive"));
            download(p, &archive).await.with_context(|| p.url.split('/').nth(2).unwrap_or(p.url).to_string())?;
        }
        let into = part.path().join("tool");
        let made = tokio::task::spawn_blocking({
            let (from, into) = (part.path().to_path_buf(), into.clone());
            move || unpack(tool, &from, &into)
        });
        made.await??;
        let _ = std::fs::remove_dir_all(&folder);
        // A virus scanner reading the new files can hold them for a moment.
        for wait in [1u64, 2, 4, 8, 0] {
            match std::fs::rename(&into, &folder) {
                Ok(()) => break,
                Err(e) if wait == 0 => return Err(e).context("putting it in place"),
                Err(_) => tokio::time::sleep(Duration::from_secs(wait)).await,
            }
        }
        std::fs::write(&ready, "")?;
        // Versions from before an update of Sidle; one in use stays until the next time.
        for old in std::fs::read_dir(&root)?.flatten() {
            let old_name = old.file_name().to_string_lossy().into_owned();
            if old_name != name && old_name.starts_with(&format!("{}-", tool.words[0])) {
                let _ = std::fs::remove_dir_all(old.path());
            }
        }
        let _ = say.send(format!("{} is ready.", tool.name));
        Ok(folder)
    }

    async fn download(part: &Part, to: &Path) -> Result<()> {
        let client = reqwest::Client::builder().https_only(true).connect_timeout(Duration::from_secs(20)).read_timeout(Duration::from_secs(45)).build()?;
        let mut last = None;
        for _ in 0..3 {
            let attempt = async {
                let mut response = client.get(part.url).send().await?.error_for_status()?;
                let mut file = std::fs::File::create(to)?;
                let mut sum = Sha256::new();
                while let Some(chunk) = response.chunk().await? {
                    sum.update(&chunk);
                    file.write_all(&chunk)?;
                }
                if hex::encode(sum.finalize()) != part.sha256 {
                    bail!("the file is not the one Sidle expects");
                }
                anyhow::Ok(())
            };
            match attempt.await {
                Ok(()) => return Ok(()),
                Err(e) => last = Some(e),
            }
        }
        Err(last.context("not tried")?)
    }

    fn unpack(tool: &Tool, from: &Path, into: &Path) -> Result<()> {
        // Windows' own tar reads zip files as well.
        let tar = Path::new(&std::env::var_os("SystemRoot").context("no SystemRoot")?).join("System32").join("tar.exe");
        for (i, part) in tool.parts.iter().enumerate() {
            let to = into.join(part.to);
            std::fs::create_dir_all(&to)?;
            let archive = from.join(format!("{i}.archive"));
            let mut cmd = std::process::Command::new(&tar);
            cmd.arg("-xf").arg(&archive).arg("-C").arg(&to).creation_flags(CREATE_NO_WINDOW);
            if part.strip > 0 {
                cmd.arg(format!("--strip-components={}", part.strip));
            }
            if !part.only.is_empty() {
                cmd.arg(part.only);
            }
            let out = cmd.output().context("starting tar.exe")?;
            if !out.status.success() {
                bail!("unpacking failed: {}", String::from_utf8_lossy(&out.stderr).lines().next().unwrap_or_default());
            }
            std::fs::remove_file(&archive)?;
        }
        for (name, text) in tool.scripts {
            std::fs::write(into.join(name), text)?;
        }
        if tool.paths {
            redirect(into)?;
            for bin in tool.bin {
                std::fs::write(into.join(bin).join(PATH_DLL), PATH_DLL_BYTES)?;
            }
        }
        Ok(())
    }

    /// Points every program under `dir` that asks for a file's path at Sidle's DLL, which
    /// goes beside it.
    fn redirect(dir: &Path) -> Result<()> {
        let mut changed = false;
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            if path.is_dir() {
                redirect(&path)?;
            } else if path.extension().is_some_and(|e| ["exe", "dll", "pyd"].iter().any(|n| e.eq_ignore_ascii_case(n))) {
                if let Some(new) = crate::pe::redirect(&std::fs::read(&path)?, PATH_DLL, &PATH_FUNCTIONS) {
                    std::fs::write(&path, new)?;
                    changed = true;
                }
            }
        }
        if changed {
            std::fs::write(dir.join(PATH_DLL), PATH_DLL_BYTES)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_names_the_languages_it_needs() {
        let names = |argv: &[&str]| wanted(&argv.iter().map(|a| a.to_string()).collect::<Vec<_>>()).iter().map(|t| t.name).collect::<Vec<_>>();
        assert_eq!(names(&["npm", "run", "dev"]), ["Node.js"]);
        assert_eq!(names(&["cmd", "/d", "/c", "python -m venv .venv && .venv\\Scripts\\pip install -q x && .venv\\Scripts\\python app.py"]), ["Python"]);
        assert_eq!(names(&["cmd", "/d", "/c", "cmake -S . -B build && cmake --build build"]), ["C and C++"]);
        assert_eq!(names(&["./gradlew.bat", "build"]), ["Java"]);
        assert_eq!(names(&["C:\\x\\tool.exe"]), Vec::<&str>::new());
        assert_eq!(names(&["cargo", "run", "--release"]), ["Rust"]);
    }

    #[test]
    fn every_download_is_fixed_and_from_https() {
        for part in TOOLS.iter().flat_map(|t| t.parts) {
            assert!(part.url.starts_with("https://") && part.sha256.len() == 64 && part.sha256.bytes().all(|b| b.is_ascii_hexdigit()), "{}", part.url);
        }
    }
}
