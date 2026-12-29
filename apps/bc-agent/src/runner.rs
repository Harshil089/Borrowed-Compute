//! Runs one job in a fresh workspace and streams its output.
//!
//! Phase one: the workspace is a temporary directory that is deleted after the job, and
//! every process the job started is killed when it ends. The dedicated `_bcjob` user and
//! the Seatbelt profile come in Phase two.

use std::path::{Component, Path, PathBuf};
use std::process::ExitStatus;
#[cfg(unix)]
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use bc_proto::wire::{AgentMsg, JobRequest, JobUsage, OutputStream};
use tokio::io::{AsyncRead, AsyncReadExt};
#[cfg(unix)]
use tokio::process::{ChildStderr, ChildStdout};
use tokio::sync::mpsc;

const READ_CHUNK: usize = 16 * 1024;

#[derive(Debug, Clone)]
pub struct RunnerConfig {
    /// Parent directory for job workspaces.
    pub work_root: PathBuf,
    /// Used when the job sets no timeout.
    pub default_timeout: Duration,
    /// Localhost ports jobs may not connect to, beyond the sandbox's own list: the
    /// built-in cloud's, when this Mac hosts it.
    pub denied_ports: Vec<u16>,
    /// The job is a guest's: someone on another account, trusted less than the owner's own
    /// devices, so the sandbox lets it reach only web ports (see `sandbox::profile`).
    pub guest: bool,
}

impl Default for RunnerConfig {
    fn default() -> Self {
        RunnerConfig {
            work_root: std::env::temp_dir().join("borrowed-compute"),
            default_timeout: Duration::from_secs(60 * 60),
            denied_ports: Vec::new(), guest: false,
        }
    }
}

/// The uploaded project as a tar stream: a temporary file on disk, or bytes in tests.
pub type Archive = Box<dyn std::io::Read + Send>;

/// Runs the job and sends `Started`, `Output` and a final `Exited` or `Failed` to `tx`.
/// Returns the workspace path, which no longer exists when this returns.
pub async fn run_job(
    config: &RunnerConfig,
    req: &JobRequest,
    archive: Archive,
    tx: mpsc::Sender<AgentMsg>,
) -> PathBuf {
    run_job_with(config, req, archive, tx, None).await
}

/// A running job, as services see it: enough to find the ports it listens on and to
/// connect to them.
#[derive(Clone)]
pub struct StartedJob {
    /// The job's process, which leads its process group on a Mac.
    pub pid: u32,
    #[cfg(windows)]
    pub job: crate::sandbox_windows::JobHandle,
}

impl StartedJob {
    /// TCP ports the job's processes listen on. Forwarding is limited to these, so a paired
    /// device reaches its own service and nothing else on this device's localhost.
    pub fn listening_ports(&self) -> Vec<u16> {
        #[cfg(windows)]
        return self.job.listening_ports();
        #[cfg(not(windows))]
        return crate::services::listening_ports(self.pid);
    }
}

/// [`run_job`], also sending the started job to `started` once it runs, so services can
/// find and reach the ports the job listens on.
pub async fn run_job_with(
    config: &RunnerConfig,
    req: &JobRequest,
    archive: Archive,
    tx: mpsc::Sender<AgentMsg>,
    pid: Option<tokio::sync::oneshot::Sender<StartedJob>>,
) -> PathBuf {
    let workspace = match prepare(config, archive).await {
        Ok(ws) => ws,
        Err(e) => {
            let _ = tx
                .send(AgentMsg::Failed {
                    reason: format!("preparing workspace: {e:#}"),
                })
                .await;
            return PathBuf::new();
        }
    };
    let path = workspace.path().to_path_buf();
    let last = match execute(config, req, &path.join(PROJECT_DIR), &path.join(CACHE_DIR), &tx, pid).await {
        Ok(exited) => exited,
        Err(e) => AgentMsg::Failed {
            reason: format!("{e:#}"),
        },
    };
    let _ = tx.send(last).await;
    // Deleting the workspace keeps the promise that nothing stays on the Mac.
    drop(workspace);
    path
}

/// The uploaded project, inside the job's workspace.
const PROJECT_DIR: &str = "project";
/// Every cache and temporary file the job's tools write, also inside the workspace, so
/// deleting the workspace deletes them too.
const CACHE_DIR: &str = "cache";

async fn prepare(config: &RunnerConfig, archive: Archive) -> Result<tempfile::TempDir> {
    tokio::fs::create_dir_all(&config.work_root)
        .await
        .with_context(|| format!("creating {}", config.work_root.display()))?;
    let workspace = tempfile::Builder::new()
        .prefix("job-")
        .tempdir_in(&config.work_root)?;
    let root = workspace.path().join(PROJECT_DIR);
    tokio::fs::create_dir_all(workspace.path().join(CACHE_DIR).join("tmp")).await?;
    tokio::fs::create_dir_all(&root).await?;
    tokio::task::spawn_blocking(move || unpack(archive, &root)).await??;
    Ok(workspace)
}

/// Unpacks a tar archive, refusing any entry that would land outside `root`.
fn unpack(archive: impl std::io::Read, root: &Path) -> Result<()> {
    let mut archive = std::io::BufReader::new(archive);
    // A zstd frame starts with these bytes; a tar starts with a file name.
    let zstd = std::io::BufRead::fill_buf(&mut archive)?.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]);
    let archive: Box<dyn std::io::Read> = match zstd {
        // Capped like a plain upload, so a small compressed one cannot fill the disk.
        true => Box::new(std::io::Read::take(zstd::stream::Decoder::with_buffer(archive)?, bc_proto::wire::MAX_ARCHIVE_BYTES)),
        false => Box::new(archive),
    };
    let mut tar = tar::Archive::new(archive);
    tar.set_preserve_permissions(true);
    for entry in tar.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        if !is_inside(&path) {
            bail!("archive entry {} escapes the workspace", path.display());
        }
        if !entry.unpack_in(root)? {
            bail!("archive entry {} escapes the workspace", path.display());
        }
    }
    Ok(())
}

fn is_inside(path: &Path) -> bool {
    path.components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

/// Points every common tool's dependency cache and temporary files into `cache`, which
/// is deleted with the workspace. Nothing a job downloads (crates, npm packages, wheels,
/// Go modules, Maven artifacts) outlives it: each run starts from empty caches, by the
/// owner's choice of zero data on the Mac. Installed toolchains are left where they are.
pub(crate) fn isolated_env(cache: &Path) -> Vec<(&'static str, std::ffi::OsString)> {
    let dir = |name: &str| cache.join(name).into_os_string();
    let mut env = vec![
        ("TMPDIR", dir("tmp")),
        ("XDG_CACHE_HOME", dir("xdg")),
        // Rust: downloaded crates and git checkouts. Toolchains stay in RUSTUP_HOME.
        ("CARGO_HOME", dir("cargo")),
        // JavaScript package managers.
        ("npm_config_cache", dir("npm")),
        ("npm_config_store_dir", dir("pnpm")),
        ("YARN_CACHE_FOLDER", dir("yarn")),
        ("BUN_INSTALL_CACHE_DIR", dir("bun")),
        // Python.
        ("PIP_CACHE_DIR", dir("pip")),
        ("UV_CACHE_DIR", dir("uv")),
        ("POETRY_CACHE_DIR", dir("poetry")),
        ("PYTHONPYCACHEPREFIX", dir("pycache")),
        // Go: modules and the build cache.
        ("GOMODCACHE", dir("go-mod")),
        ("GOCACHE", dir("go-build")),
        ("GOPATH", dir("go")),
        // JVM and .NET.
        ("GRADLE_USER_HOME", dir("gradle")),
        ("MAVEN_OPTS", format!("-Dmaven.repo.local={}", cache.join("m2").display()).into()),
        ("NUGET_PACKAGES", dir("nuget")),
        ("DOTNET_CLI_HOME", dir("dotnet")),
        // git fails outright when it cannot read ~/.gitconfig, which the sandbox hides.
        ("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" }.into()),
    ];
    // Windows tools take their temporary and settings folders from these instead.
    if cfg!(windows) {
        env.extend([("TEMP", dir("tmp")), ("TMP", dir("tmp")), ("APPDATA", dir("appdata")), ("LOCALAPPDATA", dir("localappdata"))]);
    }
    // rustup normally finds its toolchains through CARGO_HOME's sibling; moving CARGO_HOME
    // must not hide them, so name RUSTUP_HOME explicitly.
    if std::env::var_os("RUSTUP_HOME").is_none() {
        if let Some(home) = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }) {
            let rustup = Path::new(&home).join(".rustup");
            if rustup.is_dir() {
                env.push(("RUSTUP_HOME", rustup.into_os_string()));
            }
        }
    }
    env
}

/// The PATH a job runs with. An app started from Finder gets only the system folders
/// (`/usr/bin:/bin:/usr/sbin:/sbin`), which hides tools installed by Homebrew, rustup,
/// nvm and the like. Jobs get the PATH of the user's login shell instead, the one their
/// terminal uses, asked once and then reused.
#[cfg(unix)]
pub async fn job_path() -> Option<std::ffi::OsString> {
    static PATH: tokio::sync::OnceCell<Option<std::ffi::OsString>> = tokio::sync::OnceCell::const_new();
    PATH.get_or_init(login_shell_path).await.clone()
}

#[cfg(unix)]
async fn login_shell_path() -> Option<std::ffi::OsString> {
    const MARK: &str = "__BC_PATH__";
    // The user's shell when set and present; otherwise the first system shell that
    // exists, so an environment without zsh (a container, typically) still resolves
    // a login shell instead of failing the spawn.
    let candidates: Vec<String> = [std::env::var("SHELL").ok(), Some("/bin/zsh".into()), Some("/bin/bash".into()), Some("/bin/sh".into())].into_iter().flatten().collect();
    let shell = candidates.iter().find(|p| std::path::Path::new(p).is_file())?;
    // Interactive and login, so both .zprofile and .zshrc (where nvm and the like live)
    // have run. The marks separate PATH from anything those files print.
    let mut cmd = tokio::process::Command::new(shell);
    cmd.args(["-l", "-i", "-c", &format!("printf '{MARK}%s{MARK}' \"$PATH\"")])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(10), cmd.output()).await.ok()?.ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let shell_path = text.split(MARK).nth(1).filter(|p| !p.is_empty())?;
    // Keep anything the agent itself had that the shell does not.
    let mut dirs: Vec<std::path::PathBuf> = std::env::split_paths(shell_path).collect();
    if let Some(own) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&own) {
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
    }
    std::env::join_paths(dirs).ok()
}

/// On Windows an app keeps the PATH it was started with, so a tool installed since would
/// stay unknown until the app restarts. This is the one a new terminal would get.
#[cfg(windows)]
pub async fn job_path() -> Option<std::ffi::OsString> {
    crate::sandbox_windows::current_path()
}

async fn execute(
    config: &RunnerConfig,
    req: &JobRequest,
    root: &Path,
    cache: &Path,
    tx: &mpsc::Sender<AgentMsg>,
    pid_sink: Option<tokio::sync::oneshot::Sender<StartedJob>>,
) -> Result<AgentMsg> {
    let workdir_rel = Path::new(&req.workdir);
    if !is_inside(workdir_rel) {
        bail!("workdir {} is outside the project", req.workdir);
    }
    let workdir = root.join(workdir_rel);
    if !workdir.is_dir() {
        bail!("workdir {} does not exist in the uploaded project", req.workdir);
    }
    let (program, args) = req.argv.split_first().context("empty argv")?;

    let path = job_path().await;
    // The Microsoft Store's stand-ins (`python.exe` that opens the Store) cannot start in
    // a job and hide the real program behind them.
    #[cfg(windows)]
    let path = path.and_then(|p| std::env::join_paths(std::env::split_paths(&p).filter(|d| !d.ends_with("Microsoft\\WindowsApps"))).ok());
    let seq = Arc::new(AtomicU64::new(0));
    // A language this PC lacks is fetched now, so its programs are found below.
    #[cfg(windows)]
    let (path, tool_env) = {
        let (say, mut said) = tokio::sync::mpsc::unbounded_channel::<String>();
        let telling = tokio::spawn({
            let (tx, seq) = (tx.clone(), seq.clone());
            async move {
                while let Some(line) = said.recv().await {
                    eprintln!("{line}");
                    let data = format!("Sidle: {line}\r\n").into_bytes();
                    let _ = tx.send(AgentMsg::Output { stream: OutputStream::Stderr, seq: seq.fetch_add(1, Ordering::Relaxed), data }).await;
                }
            }
        });
        let old = path.unwrap_or_default();
        let job_env = [("PATH".into(), old.clone())];
        let brought = crate::tools::bring(&config.work_root, &req.argv, &old, &job_env, &say).await;
        drop(say);
        let _ = telling.await;
        let all = brought.path.into_iter().chain(std::env::split_paths(&old));
        (Some(std::env::join_paths(all).context("the job's PATH")?), brought.env)
    };
    // Resolve the program on the job's PATH; Command looks it up on the agent's own.
    let lookup = path.clone().or_else(|| std::env::var_os("PATH"));
    let program_path = find_program(program, lookup.as_deref(), &workdir);
    // The workspace holds both the project and the job's caches.
    let workspace = root.parent().unwrap_or(root);
    let mut envs: Vec<(std::ffi::OsString, std::ffi::OsString)> = Vec::new();
    if let Some(path) = &path {
        envs.push(("PATH".into(), path.clone()));
    }
    envs.extend(req.env.iter().map(|(k, v)| (k.into(), v.into())));
    // After the job's own env, so a job cannot point a cache back outside its workspace.
    envs.extend(isolated_env(cache).into_iter().map(|(k, v)| (k.into(), v)));
    #[cfg(windows)]
    envs.extend(tool_env);
    #[cfg(target_os = "macos")]
    envs.push(("HOME".into(), crate::sandbox::job_home(cache).context("making the job's home folder")?.into_os_string()));

    #[cfg(unix)]
    let (t0, pid, group, mut wait, stdout, stderr) = {
        let wrapper = crate::sandbox::wrapper(workspace, path.as_deref(), &config.denied_ports, config.guest);
        // Under the sandbox, sandbox-exec itself always starts, so check the program here to
        // keep a clear "not found" instead of a bare exit code.
        if wrapper.is_some() && !(program_path.is_absolute() && program_path.is_file()) {
            bail!("starting {program:?}: not found on this Mac");
        }
        let mut cmd = match wrapper {
            Some(wrapper) => {
                let mut cmd = std::process::Command::new(&wrapper[0]);
                cmd.args(&wrapper[1..]).arg(&program_path);
                cmd
            }
            None => std::process::Command::new(&program_path),
        };
        cmd.args(args)
            .current_dir(&workdir)
            .envs(envs)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // Own process group, so the job and everything it starts can be killed together.
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);

        let t0 = Instant::now();
        let mut child = cmd
            .spawn()
            .with_context(|| format!("starting {program:?}"))?;
        let pid = child.id();
        let stdout = ChildStdout::from_std(child.stdout.take().context("no stdout")?)?;
        let stderr = ChildStderr::from_std(child.stderr.take().context("no stderr")?)?;
        // The wait runs on its own thread and reaps the process even if this job is
        // abandoned: the group guard kills the job, and the wait then returns.
        let wait = tokio::task::spawn_blocking(move || wait_with_usage(child));
        (t0, pid, GroupGuard(Some(pid)), wait, stdout, stderr)
    };
    #[cfg(windows)]
    let mut no_node = None;
    #[cfg(windows)]
    let (t0, pid, group, mut wait, stdout, stderr) = {
        // The AppContainer starts the program itself, so a missing one fails at start.
        if !(program_path.is_absolute() && program_path.is_file()) {
            bail!("starting {program:?}: not found on this PC");
        }
        let confinement = crate::sandbox_windows::Confinement::for_job(config.guest);
        let t0 = Instant::now();
        // On its own thread: the first job may wait while Node is made ready.
        let (args, dir, space) = (args.to_vec(), workdir.clone(), workspace.to_path_buf());
        let spawned = tokio::task::spawn_blocking(move || crate::sandbox_windows::spawn(&program_path, &args, &dir, &envs, &space, confinement))
            .await?
            .with_context(|| format!("starting {program:?}"))?;
        let process = spawned.process;
        no_node = spawned.no_node.or(no_node);
        let wait = tokio::task::spawn_blocking(move || {
            crate::sandbox_windows::wait(&process).map(|code| (std::os::windows::process::ExitStatusExt::from_raw(code), None))
        });
        let stdout = tokio::fs::File::from_std(spawned.stdout);
        let stderr = tokio::fs::File::from_std(spawned.stderr);
        (t0, spawned.pid, spawned.group, wait, stdout, stderr)
    };

    if let Some(sink) = pid_sink {
        #[cfg(windows)]
        let _ = sink.send(StartedJob { pid, job: group.handle() });
        #[cfg(not(windows))]
        let _ = sink.send(StartedJob { pid });
    }
    let _ = tx.send(AgentMsg::Started).await;

    // Only this computer knows why; the job itself sees no more than "not recognized".
    #[cfg(windows)]
    if let Some(why) = no_node.filter(|_| uses_node(&req.argv)) {
        let data = format!("Sidle: {why}\r\n").into_bytes();
        let _ = tx.send(AgentMsg::Output { stream: OutputStream::Stderr, seq: seq.fetch_add(1, Ordering::Relaxed), data }).await;
    }
    let stdout = tokio::spawn(pump(stdout, OutputStream::Stdout, seq.clone(), tx.clone()));
    let stderr = tokio::spawn(pump(stderr, OutputStream::Stderr, seq, tx.clone()));

    // Services run until stopped, so they have no limit.
    let limit = match req.timeout_secs {
        _ if req.service => None,
        Some(secs) => Some(Duration::from_secs(secs)),
        None => Some(config.default_timeout),
    };
    let waited = match limit {
        Some(limit) => tokio::time::timeout(limit, &mut wait).await.ok(),
        None => Some((&mut wait).await),
    };
    let ((status, usage), timed_out): ((ExitStatus, Option<JobUsage>), bool) = match waited {
        Some(waited) => (waited??, false),
        None => {
            group.kill();
            (wait.await??, true)
        }
    };
    let wall = t0.elapsed();
    // The Job Object counts every process the job ran, so read it before it goes.
    #[cfg(windows)]
    let usage = usage.or_else(|| {
        group.usage().map(|(user_ms, system_ms, max_rss_bytes)| JobUsage { wall_ms: 0, user_ms, system_ms, max_rss_bytes })
    });
    // Background processes left by the job would keep its output pipes open.
    drop(group);
    // Nothing of the job is left to write; a pipe someone else still holds is not waited for.
    let _ = tokio::time::timeout(Duration::from_secs(10), async { (stdout.await, stderr.await) }).await;

    Ok(AgentMsg::Exited {
        code: if timed_out { None } else { status.code() },
        timed_out,
        usage: usage.map(|u| JobUsage { wall_ms: wall.as_millis() as u64, ..u }),
    })
}

/// Waits for the job's process and reads what it and the processes it waited for used.
#[cfg(unix)]
fn wait_with_usage(child: std::process::Child) -> std::io::Result<(ExitStatus, Option<JobUsage>)> {
    use std::os::unix::process::ExitStatusExt;

    let pid = child.id() as libc::pid_t;
    // Waiting by pid reaps the process; `child` is never waited on, so dropping it is safe.
    drop(child);
    let mut status = 0;
    // SAFETY: rusage is plain data that wait4 fills in.
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    loop {
        // SAFETY: valid pointers to locals; pid is our own unreaped child.
        if unsafe { libc::wait4(pid, &mut status, 0, &mut ru) } == pid {
            break;
        }
        let err = std::io::Error::last_os_error();
        if err.kind() != std::io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
    let ms = |t: libc::timeval| t.tv_sec as u64 * 1000 + t.tv_usec as u64 / 1000;
    // macOS reports peak memory in bytes, Linux in kilobytes.
    let rss_unit = if cfg!(target_os = "macos") { 1 } else { 1024 };
    let usage = JobUsage {
        wall_ms: 0,
        user_ms: ms(ru.ru_utime),
        system_ms: ms(ru.ru_stime),
        max_rss_bytes: ru.ru_maxrss as u64 * rss_unit,
    };
    Ok((ExitStatus::from_raw(status), Some(usage)))
}

/// Whether a command names one of Node's programs, in a shell script too.
#[cfg(any(windows, test))]
fn uses_node(argv: &[String]) -> bool {
    let words = argv.iter().flat_map(|a| a.split(|c: char| c.is_whitespace() || "&|;\"()".contains(c)));
    words.map(|w| w.trim_end_matches(".cmd").trim_end_matches(".exe")).any(|w| ["node", "npm", "npx", "pnpm", "yarn", "corepack"].contains(&w))
}

async fn pump(
    mut reader: impl AsyncRead + Unpin,
    stream: OutputStream,
    seq: Arc<AtomicU64>,
    tx: mpsc::Sender<AgentMsg>,
) {
    let mut buf = vec![0u8; READ_CHUNK];
    loop {
        match reader.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                #[cfg(test)]
                if std::env::var_os("SIDLE_TEST_BARE").is_some() {
                    eprint!("{}", String::from_utf8_lossy(&buf[..n]));
                }
                let msg = AgentMsg::Output {
                    stream,
                    seq: seq.fetch_add(1, Ordering::Relaxed),
                    data: buf[..n].to_vec(),
                };
                if tx.send(msg).await.is_err() {
                    return;
                }
            }
        }
    }
}

/// Kills the job's process group when dropped: at the normal end of a job, and also when
/// the job is abandoned mid-run (cancelled, or the client went away), so processes it
/// started never outlive it. On Windows `sandbox_windows::Group` does the same.
#[cfg(unix)]
struct GroupGuard(Option<u32>);

#[cfg(unix)]
impl GroupGuard {
    fn kill(&self) {
        kill_group(self.0);
    }
}

#[cfg(unix)]
impl Drop for GroupGuard {
    fn drop(&mut self) {
        kill_group(self.0.take());
    }
}

#[cfg(unix)]
fn kill_group(pid: Option<u32>) {
    if let Some(pid) = pid {
        // SAFETY: killpg only sends a signal; a stale group id fails harmlessly with ESRCH.
        unsafe {
            libc::killpg(pid as libc::pid_t, libc::SIGKILL);
        }
    }
}

/// The program to start: a path relative to the job's folder when it names one, else the
/// first match on `path`. Windows also tries each `PATHEXT` extension, so `npm` finds
/// `npm.cmd`.
fn find_program(program: &str, path: Option<&std::ffi::OsStr>, workdir: &Path) -> PathBuf {
    let extensions: Vec<String> = if cfg!(windows) {
        let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
        let pathext = pathext.split(';').filter(|e| !e.is_empty()).map(str::to_owned);
        // A bare name only when it already has an extension: Node puts an extensionless
        // shell script `npm` beside `npm.cmd`, which Windows cannot start.
        let bare = Path::new(program).extension().is_some().then(String::new);
        bare.into_iter().chain(pathext).collect()
    } else {
        vec![String::new()]
    };
    let with_extension = |base: PathBuf| {
        extensions.iter().map(move |e| {
            let mut name = base.clone().into_os_string();
            name.push(e);
            PathBuf::from(name)
        })
    };
    let names_a_path = program.contains('/') || (cfg!(windows) && program.contains('\\'));
    if names_a_path {
        // Without `.` parts and with native separators: cmd.exe reads `/name` in
        // `project\./name.cmd` as a switch and tries to run the folder.
        let relative: PathBuf = Path::new(program).components().filter(|c| !matches!(c, Component::CurDir)).collect();
        let path = workdir.join(relative);
        return with_extension(path.clone()).find(|c| c.is_file()).unwrap_or(path);
    }
    path.into_iter()
        .flat_map(std::env::split_paths)
        .flat_map(|dir| with_extension(dir.join(program)))
        .find(|c| c.is_file())
        .unwrap_or_else(|| PathBuf::from(program))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn archive(files: &[(&str, &str)]) -> Archive {
        let mut builder = tar::Builder::new(Vec::new());
        for (path, body) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(body.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, path, body.as_bytes())
                .unwrap();
        }
        Box::new(std::io::Cursor::new(builder.into_inner().unwrap()))
    }

    fn request(argv: &[&str], timeout_secs: Option<u64>) -> JobRequest {
        JobRequest {
            job_id: "test".into(),
            argv: argv.iter().map(|s| s.to_string()).collect(),
            workdir: ".".into(),
            env: BTreeMap::from([("BC_TEST".into(), "yes".into())]),
            timeout_secs,
            service: false,
            archive_bytes: 0,
        }
    }

    async fn run(req: JobRequest, archive: Archive) -> (Vec<AgentMsg>, PathBuf, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let config = RunnerConfig {
            work_root: root.path().to_path_buf(),
            default_timeout: Duration::from_secs(30),
            denied_ports: Vec::new(), guest: false,
        };
        let (tx, mut rx) = mpsc::channel(64);
        // Read while the job runs, or one that prints a lot waits for ever.
        let read = async {
            let mut msgs = Vec::new();
            while let Some(m) = rx.recv().await {
                msgs.push(m);
            }
            msgs
        };
        let (ws, msgs) = tokio::join!(run_job(&config, &req, archive, tx), read);
        (msgs, ws, root.keep())
    }

    fn output(msgs: &[AgentMsg], want: OutputStream) -> String {
        let mut out = Vec::new();
        for m in msgs {
            if let AgentMsg::Output { stream, data, .. } = m {
                if *stream == want {
                    out.extend_from_slice(data);
                }
            }
        }
        String::from_utf8(out).unwrap()
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn runs_job_in_uploaded_project() {
        let (msgs, ws, root) = run(
            request(
                &["sh", "-c", "cat hello.txt; echo $BC_TEST; echo oops >&2; exit 3"],
                None,
            ),
            archive(&[("hello.txt", "hi from windows\n")]),
        )
        .await;
        assert_eq!(msgs.first(), Some(&AgentMsg::Started));
        assert_eq!(output(&msgs, OutputStream::Stdout), "hi from windows\nyes\n");
        assert_eq!(output(&msgs, OutputStream::Stderr), "oops\n");
        match msgs.last() {
            Some(AgentMsg::Exited { code: Some(3), timed_out: false, usage: Some(u) }) => {
                assert!(u.wall_ms < 10_000, "{u:?}");
                assert!(u.max_rss_bytes > 100_000, "peak memory looks wrong: {u:?}");
            }
            other => panic!("unexpected end {other:?}"),
        }
        assert!(!ws.exists(), "workspace must be deleted after the job");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn times_out_and_kills_background_processes() {
        let (msgs, _ws, root) = run(
            request(&["sh", "-c", "sleep 30 & sleep 30"], Some(1)),
            archive(&[]),
        )
        .await;
        assert!(matches!(
            msgs.last(),
            Some(AgentMsg::Exited { code: None, timed_out: true, usage: Some(_) })
        ));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn abandoned_job_kills_its_process_group() {
        let root = tempfile::tempdir().unwrap();
        let config = RunnerConfig {
            work_root: root.path().to_path_buf(),
            default_timeout: Duration::from_secs(30),
            denied_ports: Vec::new(), guest: false,
        };
        let req = request(&["sh", "-c", "sleep 4711 & sleep 4712"], None);
        let (tx, mut rx) = mpsc::channel(64);
        let job = tokio::spawn(async move { run_job(&config, &req, archive(&[]), tx).await });
        assert_eq!(rx.recv().await, Some(AgentMsg::Started));
        tokio::time::sleep(Duration::from_millis(300)).await;

        // What the server does when the client cancels or disconnects.
        job.abort();
        let _ = job.await;
        tokio::time::sleep(Duration::from_millis(300)).await;

        let left = std::process::Command::new("pgrep")
            .args(["-f", "sleep 471[12]"])
            .output()
            .unwrap();
        assert!(
            left.stdout.is_empty(),
            "processes outlived the job: {}",
            String::from_utf8_lossy(&left.stdout)
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn counts_cpu_of_processes_the_job_waits_for() {
        // The busy loop runs in a child of `sh`, which waits for it.
        let (msgs, _ws, root) = run(
            request(&["sh", "-c", "sh -c 'i=0; while [ $i -lt 300000 ]; do i=$((i+1)); done'"], None),
            archive(&[]),
        )
        .await;
        match msgs.last() {
            Some(AgentMsg::Exited { code: Some(0), usage: Some(u), .. }) => {
                assert!(u.user_ms + u.system_ms >= 50, "child CPU not counted: {u:?}");
                assert!(u.wall_ms >= u.user_ms / 2, "{u:?}");
            }
            other => panic!("unexpected end {other:?}"),
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn caches_live_in_the_workspace_and_go_with_it() {
        // The job writes into every cache it is given and prints where they are.
        let script = "for d in \"$CARGO_HOME\" \"$npm_config_cache\" \"$PIP_CACHE_DIR\" \"$GOMODCACHE\" \"$TMPDIR\"; \
                      do mkdir -p \"$d\" && echo x > \"$d/written\" && echo \"$d\"; done";
        let mut req = request(&["sh", "-c", script], None);
        // A job trying to keep its cache elsewhere is overridden.
        req.env.insert("CARGO_HOME".into(), "/tmp/bc-escape".into());
        let (msgs, ws, root) = run(req, archive(&[])).await;
        let printed = output(&msgs, OutputStream::Stdout);
        let dirs: Vec<&str> = printed.lines().collect();
        assert_eq!(dirs.len(), 5, "{printed}");
        for dir in &dirs {
            assert!(Path::new(dir).starts_with(&ws), "{dir} is outside the workspace {}", ws.display());
        }
        assert!(!ws.exists(), "the workspace and its caches must be deleted");
        assert!(!Path::new("/tmp/bc-escape/written").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Tools that save settings at home can, in a home that goes with the job; the owner's
    /// stays closed, and its toolchains are still found through it.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_job_has_a_home_of_its_own() {
        let owner = std::env::var("HOME").unwrap();
        let script = format!(
            "mkdir -p \"$HOME/Library/Preferences/tool\" && echo x > \"$HOME/Library/Preferences/tool/c.json\" && echo \"$HOME\"; \
             ls \"$HOME\"; touch '{owner}/Library/Preferences/bc-test-escape' && echo ESCAPED"
        );
        let (msgs, ws, root) = run(request(&["sh", "-c", &script], None), archive(&[])).await;
        let printed = output(&msgs, OutputStream::Stdout);
        let home = printed.lines().next().unwrap_or_default();
        assert!(Path::new(home).starts_with(&ws), "{home} is outside {}", ws.display());
        assert!(!printed.contains("ESCAPED") && !Path::new(&owner).join("Library/Preferences/bc-test-escape").exists());
        assert!(!ws.exists());
        // Deleting the job's home leaves what its links point to.
        for tools in [".rustup", ".nvm", ".bun"].iter().map(|t| Path::new(&owner).join(t)).filter(|t| t.is_dir()) {
            assert!(std::fs::read_dir(&tools).unwrap().next().is_some(), "{}", tools.display());
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn jobs_get_the_login_shell_path() {
        let path = job_path().await.expect("a login shell PATH");
        let dirs: Vec<_> = std::env::split_paths(&path).collect();
        assert!(dirs.iter().any(|d| d == Path::new("/usr/bin")), "{path:?}");
    }

    /// A job reads and writes its workspace but nothing outside it.
    #[cfg(target_os = "macos")]
    #[cfg(unix)]
    #[tokio::test]
    async fn sandbox_confines_jobs_to_their_workspace() {
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.txt");
        std::fs::write(&secret, "do not read").unwrap();
        let script = format!(
            "cat hello.txt && echo inside > made.txt && cat made.txt; \
             cat '{0}' && echo READ-OUTSIDE; \
             echo x > '{1}' && echo WROTE-OUTSIDE; \
             ls '{2}' >/dev/null 2>&1 && echo LISTED-HOME; true",
            secret.display(),
            outside.path().join("escaped.txt").display(),
            std::env::var("HOME").unwrap()
        );
        let (msgs, _ws, root) = run(request(&["sh", "-c", &script], None), archive(&[("hello.txt", "hi\n")])).await;
        let out = output(&msgs, OutputStream::Stdout);
        assert!(out.contains("hi\ninside\n"), "the workspace works: {out}");
        assert!(!out.contains("READ-OUTSIDE"), "read a file outside the workspace: {out}");
        assert!(!out.contains("WROTE-OUTSIDE"), "wrote outside the workspace: {out}");
        assert!(!out.contains("LISTED-HOME"), "listed the home folder: {out}");
        assert!(!outside.path().join("escaped.txt").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn reports_missing_program() {
        let (msgs, _ws, root) = run(request(&["no-such-program-bc"], None), archive(&[])).await;
        assert!(matches!(msgs.last(), Some(AgentMsg::Failed { .. })));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unpacks_a_zstd_archive() {
        let mut plain = Vec::new();
        archive(&[("src/a.txt", "hello")]).read_to_end(&mut plain).unwrap();
        let packed = zstd::encode_all(plain.as_slice(), 3).unwrap();
        let dir = tempfile::tempdir().unwrap();
        unpack(std::io::Cursor::new(packed), dir.path()).unwrap();
        assert_eq!(std::fs::read_to_string(dir.path().join("src/a.txt")).unwrap(), "hello");
    }

    #[test]
    fn refuses_archive_escape() {
        // tar::Builder refuses `..` paths, so write the raw header name directly.
        let mut header = tar::Header::new_gnu();
        header.as_gnu_mut().unwrap().name[..9].copy_from_slice(b"../evil.t");
        header.set_size(0);
        header.set_mode(0o644);
        header.set_cksum();
        let mut builder = tar::Builder::new(Vec::new());
        builder.append(&header, &[][..]).unwrap();
        let bytes = builder.into_inner().unwrap();

        let root = tempfile::tempdir().unwrap();
        assert!(unpack(bytes.as_slice(), root.path()).is_err());
        assert!(!root.path().parent().unwrap().join("evil.t").exists());
    }

    /// The Windows runner: an AppContainer and a Job Object around each job.
    #[cfg(windows)]
    async fn run_within(req: JobRequest, archive: Archive) -> Vec<AgentMsg> {
        // The first job of all waits for the toolchains and Node to be made ready.
        tokio::time::timeout(Duration::from_secs(180), run(req, archive))
            .await
            .expect("the job's output closed once it ended")
            .0
    }

    #[cfg(windows)]
    fn exited(msgs: &[AgentMsg]) -> (Option<i32>, bool, Option<JobUsage>) {
        match msgs.last() {
            Some(AgentMsg::Exited { code, timed_out, usage }) => (*code, *timed_out, *usage),
            other => panic!("expected Exited, got {other:?}"),
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_runs_job_in_uploaded_project() {
        let msgs = run_within(
            request(&["cmd", "/c", "type hello.txt & echo %BC_TEST% & echo oops 1>&2 & exit 3"], None),
            archive(&[("hello.txt", "hi\n")]),
        )
        .await;
        let out = output(&msgs, OutputStream::Stdout);
        assert!(out.contains("hi") && out.contains("yes"), "{out}");
        assert!(output(&msgs, OutputStream::Stderr).contains("oops"));
        let (code, timed_out, usage) = exited(&msgs);
        assert_eq!((code, timed_out), (Some(3), false));
        assert!(usage.is_some(), "the Job Object reports usage");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_runs_batch_files_from_the_project() {
        let msgs = run_within(request(&["./hello.cmd"], None), archive(&[("hello.cmd", "@echo from batch\r\n")])).await;
        assert!(output(&msgs, OutputStream::Stdout).contains("from batch"), "{msgs:?}");
        assert_eq!(exited(&msgs).0, Some(0));
    }

    /// npm is a batch file in Program Files on Windows; the runner starts the script it
    /// wraps with Node directly.
    #[cfg(windows)]
    #[tokio::test]
    async fn windows_runs_npm_from_program_files() {
        if !find_program("npm", std::env::var_os("PATH").as_deref(), Path::new(".")).is_absolute() {
            return eprintln!("npm is not installed; skipping");
        }
        let msgs = run_within(request(&["npm", "--version"], None), archive(&[])).await;
        assert_eq!(exited(&msgs).0, Some(0), "{}", output(&msgs, OutputStream::Stderr));
    }

    /// Node loads the project's own scripts inside the AppContainer.
    #[cfg(windows)]
    #[tokio::test]
    async fn windows_runs_node_scripts_from_the_project() {
        if !find_program("node", std::env::var_os("PATH").as_deref(), Path::new(".")).is_absolute() {
            return eprintln!("node is not installed; skipping");
        }
        let files = [("main.js", "console.log(require('./lib').word)"), ("lib.js", "exports.word = 'from a module'")];
        let msgs = run_within(request(&["node", "main.js"], None), archive(&files)).await;
        assert!(output(&msgs, OutputStream::Stdout).contains("from a module"), "{}", output(&msgs, OutputStream::Stderr));
    }

    /// A job reads and writes its workspace but nothing else of the owner's.
    #[cfg(windows)]
    #[tokio::test]
    async fn windows_sandbox_confines_jobs_to_their_workspace() {
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.txt");
        std::fs::write(&secret, "do not read").unwrap();
        let script = format!(
            "type hello.txt & echo inside> made.txt & type made.txt & \
             (type \"{0}\" && echo READ-OUTSIDE) & \
             (echo x> \"{1}\\made.txt\" && echo WROTE-OUTSIDE) & \
             (dir \"%USERPROFILE%\" >NUL 2>&1 && echo LISTED-HOME) & exit 0",
            secret.display(),
            outside.path().display()
        );
        let msgs = run_within(request(&["cmd", "/c", &script], None), archive(&[("hello.txt", "hi\n")])).await;
        let out = output(&msgs, OutputStream::Stdout);
        assert!(out.contains("hi") && out.contains("inside"), "{out}");
        for leak in ["do not read", "READ-OUTSIDE", "WROTE-OUTSIDE", "LISTED-HOME"] {
            assert!(!out.contains(leak), "{leak} in {out}");
        }
        assert!(!outside.path().join("made.txt").exists());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_times_out_and_counts_cpu() {
        let msgs = run_within(request(&["cmd", "/c", "for /l %i in (0,0,1) do @rem"], Some(2)), archive(&[])).await;
        let (code, timed_out, usage) = exited(&msgs);
        assert_eq!((code, timed_out), (None, true));
        assert!(usage.expect("usage").user_ms > 0);
    }

    /// A process the job left running in the background ends with the job, so the job's
    /// output closes and the run returns.
    #[cfg(windows)]
    #[tokio::test]
    async fn windows_background_processes_end_with_the_job() {
        let msgs = run_within(
            request(&["cmd", "/c", "start", "/b", "cmd", "/c", "for /l %i in (0,0,1) do @rem"], None),
            archive(&[]),
        )
        .await;
        assert!(!exited(&msgs).1);
    }

    /// pnpm links packages with junctions, which Windows does not let an AppContainer
    /// create, so sandboxed jobs ask pnpm for its hoisted layout.
    #[cfg(windows)]
    #[tokio::test]
    async fn windows_pnpm_uses_its_hoisted_layout() {
        let msgs = run_within(request(&["cmd", "/c", "echo %npm_config_node_linker%"], None), archive(&[])).await;
        assert!(output(&msgs, OutputStream::Stdout).contains("hoisted"), "{msgs:?}");
    }

    /// yarn and pnpm installed through npm run from their shims where this machine has
    /// them and opens their files to AppContainers (as `windows_runs_npm_from_program_files`).
    #[cfg(windows)]
    #[tokio::test]
    async fn windows_runs_global_yarn_and_pnpm() {
        for tool in ["yarn", "pnpm"] {
            let program = find_program(tool, std::env::var_os("PATH").as_deref(), Path::new("."));
            let Some(script) = crate::sandbox_windows::shim_script_for_tests(&program) else {
                eprintln!("{tool} is not installed through npm here; skipping");
                continue;
            };
            let read = format!("require('fs').readFileSync({:?})", script.display().to_string());
            let node = run_within(request(&["node", "-e", &read], None), archive(&[])).await;
            if exited(&node).0 != Some(0) {
                eprintln!("{tool}'s files are not open to AppContainers on this machine; skipping");
                continue;
            }
            let msgs = run_within(request(&[tool, "--version"], None), archive(&[])).await;
            assert_eq!(exited(&msgs).0, Some(0), "{tool}: {}", output(&msgs, OutputStream::Stderr));
        }
    }

    /// Global packages npm installs (yarn, pnpm) come with a batch file that only starts
    /// their script with Node; the runner starts the script directly.
    #[test]
    fn node_programs_are_recognized_in_a_command() {
        let uses = |argv: &[&str]| uses_node(&argv.iter().map(|a| a.to_string()).collect::<Vec<_>>());
        assert!(uses(&["npm", "ci"]) && uses(&["cmd", "/d", "/c", "npm ci && npm run build"]) && uses(&["node.exe", "a.js"]));
        assert!(!uses(&["python", "node_check.py"]) && !uses(&["cargo", "build"]));
    }

    #[cfg(windows)]
    #[test]
    fn windows_runs_npm_shims_with_node() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("node_modules").join("yarn").join("bin");
        std::fs::create_dir_all(&script).unwrap();
        std::fs::write(script.join("yarn.js"), "").unwrap();
        std::fs::write(dir.path().join("node.exe"), "").unwrap();
        let shim = dir.path().join("yarn.cmd");
        std::fs::write(&shim, "@ECHO off\r\nendLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & \"%_prog%\"  \"%dp0%\\node_modules\\yarn\\bin\\yarn.js\" %*\r\n").unwrap();
        let (application, line) = crate::sandbox_windows::command_line_for_tests(&shim, &["install".into()], Path::new("C:\\work"));
        assert_eq!(application, dir.path().join("node.exe").display().to_string());
        assert!(line.ends_with("yarn.js install"), "{line}");
    }

    /// Node is on this machine, or the test has nothing to say. Anything else is a failure:
    /// these tests used to skip themselves on the very problem they were for.
    #[cfg(windows)]
    async fn has_node() -> bool {
        let found = find_program("node", job_path().await.as_deref(), Path::new(".")).is_absolute();
        if !found {
            eprintln!("Node is not installed; skipping");
        }
        found
    }

    #[cfg(windows)]
    async fn run_for(secs: u64, argv: &[&str], files: &[(&str, &str)]) -> (Option<i32>, String) {
        let ran = tokio::time::timeout(Duration::from_secs(secs + 400), run(request(argv, Some(secs)), archive(files))).await;
        let (msgs, _, _) = ran.expect("the job ended");
        (exited(&msgs).0, output(&msgs, OutputStream::Stdout) + &output(&msgs, OutputStream::Stderr))
    }

    /// Node starts programs and reads what they print, wherever it is installed. Without
    /// `job_node` it waits for ever.
    #[cfg(windows)]
    #[tokio::test]
    async fn windows_node_starts_programs() {
        if !has_node().await {
            return;
        }
        let script = "const c=require('child_process');console.log('child says '+c.execFileSync(process.execPath,['-p','6*7']));\
                      c.fork(process.argv[1]||__filename,['x'],{execArgv:['-e','process.send(1)']}).on('message',()=>console.log('and answers'))";
        for argv in [&["node", "-e", script][..], &["cmd", "/d", "/c", "node main.js && npm --version"]] {
            let (code, said) = run_for(60, argv, &[("main.js", "const c=require('child_process');console.log('child says '+c.execSync('node -p 6*7'));console.log('quiet child',c.spawnSync('node',['-v'],{stdio:'ignore'}).status);c.spawn('node',['-e','process.exit(7)'],{stdio:['ignore','ignore','inherit']}).on('exit',n=>console.log('and later',n));const fs=require('fs');fs.writeFileSync(fs.mkdtempSync(require('os').tmpdir()+'/t')+'/a','x');console.log('real',fs.realpathSync.native('main.js'))")]).await;
            assert!(code == Some(0) && said.contains("child says 42"), "{argv:?}: {code:?} {said}");
            assert!(!said.contains("quiet child") || said.contains("quiet child 0") && said.contains("and later 7"), "{said}");
        }
    }

    /// What people lend a PC for: a real project's packages install and its tools build it.
    #[cfg(windows)]
    #[tokio::test]
    async fn windows_installs_and_builds_a_node_project() {
        if !has_node().await {
            return;
        }
        let package = r#"{"private":true,"type":"module","scripts":{"build":"vite build && node -e \"console.log('all done')\""},"devDependencies":{"vite":"6.4.1"}}"#;
        let files = [("package.json", package), ("index.html", "<script type=module src=/m.js></script>"), ("m.js", "console.log(1)")];
        let (code, said) = run_for(240, &["cmd", "/d", "/c", "npm install --no-audit --no-fund && npm run build"], &files).await;
        assert!(code == Some(0) && said.contains("built in") && said.contains("all done"), "{code:?} {said}");
    }

    /// What `create-next-app` makes and most Next.js apps still are: TypeScript, Tailwind 4,
    /// a Google font, an image made smaller, and `standalone`, with Turbopack configured.
    /// Tailwind, the compiler and the image library are native Windows code.
    #[cfg(windows)]
    const NEXT_APP: [(&str, &str); 9] = [
        ("package.json", r#"{"private":true,"scripts":{"build":"next build","start":"next start"},"dependencies":{"next":"16.3.8","react":"19.2.8","react-dom":"19.2.8"},"devDependencies":{"@tailwindcss/postcss":"^4","tailwindcss":"^4","typescript":"^5","@types/node":"^20","@types/react":"^19","@types/react-dom":"^19"}}"#),
        ("next.config.ts", "import type { NextConfig } from \"next\";\nconst config: NextConfig = { output: \"standalone\", turbopack: { root: __dirname } };\nexport default config;\n"),
        ("postcss.config.mjs", "export default { plugins: { \"@tailwindcss/postcss\": {} } };\n"),
        ("tsconfig.json", r#"{"compilerOptions":{"target":"ES2017","lib":["dom","dom.iterable","esnext"],"allowJs":true,"skipLibCheck":true,"strict":true,"noEmit":true,"esModuleInterop":true,"module":"esnext","moduleResolution":"bundler","resolveJsonModule":true,"isolatedModules":true,"jsx":"react-jsx","incremental":true,"plugins":[{"name":"next"}],"paths":{"@/*":["./src/*"]}},"include":["next-env.d.ts","**/*.ts","**/*.tsx",".next/types/**/*.ts"],"exclude":["node_modules"]}"#),
        ("src/app/globals.css", "@import \"tailwindcss\";\n"),
        ("src/app/layout.tsx", "import { Geist } from \"next/font/google\";\nimport \"./globals.css\";\nconst geist = Geist({ subsets: [\"latin\"] });\nexport default function Layout({ children }: { children: React.ReactNode }) {\n  return <html lang=\"en\"><body className={geist.className}>{children}</body></html>;\n}\n"),
        ("src/app/page.tsx", "import Image from \"next/image\";\nimport { words } from \"@/words\";\nexport default function Page() {\n  return <main className=\"p-[13px]\"><p>{words}</p><Image src=\"/a.png\" alt=\"\" width={64} height={64} /></main>;\n}\n"),
        ("src/words.ts", "export const words: string = \"served from a job\";\n"),
        ("ask.js", "const fs = require('fs');\nif (process.argv[2] === 'picture') {\n  fs.mkdirSync('public', { recursive: true });\n  fs.writeFileSync('public/a.png', Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==', 'base64'));\n} else {\n  const c = require('child_process').spawn('npm run start', { shell: true });\n  const get = (path) => fetch('http://localhost:3000' + path);\n  c.stderr.pipe(process.stderr);\n  c.stdout.on('data', async (d) => {\n    process.stdout.write(d);\n    if (!/Ready/.test(d)) return;\n    const page = await (await get('/')).text();\n    const css = await Promise.all([...page.matchAll(/href=\"([^\"]+\\.css[^\"]*)\"/g)].map(async (m) => (await get(m[1])).text()));\n    const picture = await get('/_next/image?url=%2Fa.png&w=64&q=75');\n    console.log('page', page.includes('served from a job'), 'styles', css.join('').includes('13px'), 'picture', picture.status);\n    process.exit(0);\n  });\n  setTimeout(() => process.exit(3), 90000);\n}\n"),
    ];
    #[cfg(windows)]
    const NEXT_LINE: &str = "node ask.js picture && npm install --no-audit --no-fund && npm run build && node ask.js";
    #[cfg(windows)]
    const NEXT_SAYS: &str = "page true styles true picture 200";

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_builds_and_serves_a_next_app() {
        let (code, said) = run_for(500, &["cmd", "/d", "/c", NEXT_LINE], &NEXT_APP).await;
        println!("{said}");
        assert!(code == Some(0) && said.contains(NEXT_SAYS), "{code:?}");
    }

    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "downloads the language"]
    async fn bare_next() {
        bare(NEXT_LINE, &NEXT_APP, &["Node.js is ready", NEXT_SAYS]).await;
    }

    /// The job's own `NUL` and pipes work in every program it starts, reads of `NUL` find
    /// nothing, and this computer's own stay what they were.
    #[cfg(windows)]
    #[tokio::test]
    async fn windows_jobs_have_devices_of_their_own() {
        if !has_node().await {
            return;
        }
        let script = "const { execSync } = require('child_process'); const fs = require('fs');\n\
                      execSync('echo secret>nul');\n\
                      setTimeout(() => { console.log('nul holds', JSON.stringify(fs.readFileSync('\\\\\\\\.\\\\NUL', 'utf8')));\n\
                      const s = require('net').createServer().listen('\\\\\\\\.\\\\pipe\\\\sidle-test', () => { console.log('pipe made'); s.close(); }); }, 500);\n";
        let (code, said) = run_for(60, &["node", "a.js"], &[("a.js", script)]).await;
        assert!(code == Some(0) && said.contains("pipe made") && said.contains("nul holds \"\""), "{code:?} {said}");
        assert_eq!(crate::sandbox_windows::device("NUL").as_deref(), Some("\\Device\\Null"));
        assert_eq!(crate::sandbox_windows::device("PIPE").as_deref(), Some("\\Device\\NamedPipe"));
    }

    /// What people type: into a folder and back, programs by their full path, `&&` chains.
    #[cfg(windows)]
    #[tokio::test]
    async fn windows_jobs_move_between_folders() {
        let files = [("server/say.cmd", "@echo server says %~1\r\n"), ("a.txt", "")];
        let line = "cd server && call say.cmd hi && cd .. && cd . && dir /b a.txt && \"%CD%\\server\\say.cmd\" again && pushd server && popd && cd";
        let (code, said) = run_for(60, &["cmd", "/d", "/c", line], &files).await;
        assert!(code == Some(0) && said.contains("server says hi") && said.contains("server says again") && said.contains(":\\project"), "{code:?} {said}");
    }

    /// Each language on a PC that has none: `SIDLE_TEST_BARE=1` hides what this one has.
    /// `cargo test -p bc-agent --lib bare_<language> -- --ignored`.
    #[cfg(windows)]
    async fn bare(line: &str, files: &[(&str, &str)], wants: &[&str]) {
        assert!(std::env::var_os("SIDLE_TEST_BARE").is_some(), "run with SIDLE_TEST_BARE=1");
        let (code, said) = run_for(600, &["cmd", "/d", "/c", line], files).await;
        assert!(code == Some(0), "{code:?}");
        for want in wants {
            assert!(said.contains(want), "no {want:?}");
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "downloads the language"]
    async fn bare_node() {
        let package = r#"{"private":true,"type":"module","scripts":{"build":"vite build"},"devDependencies":{"vite":"6.4.1"}}"#;
        let files = [("package.json", package), ("index.html", "<script type=module src=/m.js></script>"), ("m.js", "console.log(1)")];
        bare("npm install --no-audit --no-fund && npm run build", &files, &["Node.js is ready", "built in"]).await;
    }

    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "downloads the language"]
    async fn bare_python() {
        let app = "import asyncio, multiprocessing, os, subprocess, sys, tempfile\nimport requests\n\n\ndef square(x):\n    return x * x\n\n\nasync def child():\n    p = await asyncio.create_subprocess_exec(sys.executable, '-c', 'print(7)', stdout=subprocess.PIPE)\n    return (await p.communicate())[0].strip().decode()\n\n\nif __name__ == '__main__':\n    print('page', requests.get('https://pypi.org/simple/six/').status_code)\n    subprocess.run([sys.executable, '-V'], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, check=True)\n    print('pool', multiprocessing.Pool(2).map(square, [2, 3]), 'child', asyncio.run(child()))\n    os.path.realpath(tempfile.mkdtemp(), strict=True)\n    print('all done')\n";
        let files = [("app.py", app), ("test_x.py", "def test_x():\n    assert True\n")];
        let line = "python -m venv .venv && .venv\\Scripts\\pip install -q requests pytest numpy && .venv\\Scripts\\python app.py && .venv\\Scripts\\python -m pytest -q && py -3.12 -c \"print('launcher fine')\"";
        bare(line, &files, &["Python is ready", "page 200", "pool [4, 9] child 7", "all done", "1 passed", "launcher fine"]).await;
    }

    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "downloads the language"]
    async fn bare_go() {
        let files = [
            ("go.mod", "module x\n\ngo 1.22\n\nrequire github.com/google/uuid v1.6.0\n"),
            ("go.sum", "github.com/google/uuid v1.6.0 h1:NIvaJDMOsjHA8n1jAhLSgzrAzy1Hgr+hNrb57e+94F0=\ngithub.com/google/uuid v1.6.0/go.mod h1:TIyPZe4MgqvfeYDBFedMoGGpEw/LqOeaOT+nhxU+yHo=\n"),
            ("main.go", "package main\n\nimport (\n\t\"fmt\"\n\n\t\"github.com/google/uuid\"\n)\n\nfunc main() { fmt.Println(\"id\", len(uuid.NewString())) }\n"),
            ("main_test.go", "package main\n\nimport \"testing\"\n\nfunc TestX(t *testing.T) {}\n"),
        ];
        bare("go build ./... && go run . && go test ./...", &files, &["Go is ready", "id 36", "ok  "]).await;
    }

    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "downloads the language"]
    async fn bare_rust() {
        // ring is C and assembly, which its build compiles.
        let files = [
            ("Cargo.toml", "[package]\nname = \"x\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nserde = { version = \"1\", features = [\"derive\"] }\nserde_json = \"1\"\nring = \"0.17\"\n"),
            ("src/main.rs", "#[derive(serde::Serialize)]\nstruct A {\n    a: usize,\n}\n\nfn main() {\n    let a = ring::digest::digest(&ring::digest::SHA256, b\"x\").as_ref().len();\n    println!(\"{}\", serde_json::to_string(&A { a }).unwrap());\n}\n\n#[test]\nfn t() {}\n"),
        ];
        bare("cargo run --release && cargo test", &files, &["Rust is ready", "{\"a\":32}", "1 passed"]).await;
    }

    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "downloads the language"]
    async fn bare_java() {
        let pom = "<project xmlns=\"http://maven.apache.org/POM/4.0.0\"><modelVersion>4.0.0</modelVersion><groupId>x</groupId><artifactId>x</artifactId><version>1</version><properties><maven.compiler.release>21</maven.compiler.release><project.build.sourceEncoding>UTF-8</project.build.sourceEncoding></properties><dependencies><dependency><groupId>junit</groupId><artifactId>junit</artifactId><version>4.13.2</version><scope>test</scope></dependency></dependencies></project>";
        let files = [
            ("pom.xml", pom), ("settings.gradle", "rootProject.name = 'x'\n"),
            ("build.gradle", "plugins { id 'java' }\nrepositories { mavenCentral() }\ndependencies { testImplementation 'junit:junit:4.13.2' }\n"),
            ("src/main/java/A.java", "public class A { public static void main(String[] a) { System.out.println(\"java says hi\"); } }\n"),
            ("src/test/java/ATest.java", "public class ATest { @org.junit.Test public void t() {} }\n"),
        ];
        bare("mvn -B package && java -cp target/classes A && gradle build --console=plain", &files, &["Java is ready", "java says hi", "BUILD SUCCESS", "BUILD SUCCESSFUL"]).await;
    }

    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "downloads the language"]
    async fn bare_dotnet() {
        let project = "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><OutputType>Exe</OutputType><TargetFramework>net8.0</TargetFramework></PropertyGroup><ItemGroup><PackageReference Include=\"Newtonsoft.Json\" Version=\"13.0.3\"/></ItemGroup></Project>";
        let files = [("x.csproj", project), ("P.cs", "System.Console.WriteLine(\"hi \" + Newtonsoft.Json.JsonConvert.SerializeObject(new { a = 1 }));\n")];
        bare("dotnet build && dotnet run", &files, &[".NET is ready", "Build succeeded", "hi {\"a\":1}"]).await;
    }

    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "downloads the language"]
    async fn bare_cmake() {
        let files = [
            ("CMakeLists.txt", "cmake_minimum_required(VERSION 3.15)\nproject(x C CXX)\nenable_testing()\nadd_executable(x x.cpp)\nadd_test(NAME x COMMAND x)\n"),
            ("x.cpp", "#include <iostream>\n#include <vector>\n\nint main() { std::vector<int> v{1, 2}; std::cout << \"c++ says \" << v.size() << \"\\n\"; }\n"),
        ];
        bare("cmake -S . -B build && cmake --build build --parallel && ctest --test-dir build && build\\x.exe", &files, &["C and C++ is ready", "100% tests passed", "c++ says 2"]).await;
    }

    #[cfg(windows)]
    #[test]
    fn windows_finds_programs_through_pathext() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("tool"), "#!/bin/sh").unwrap();
        std::fs::write(dir.path().join("tool.cmd"), "@echo hi").unwrap();
        let found = find_program("tool", Some(dir.path().as_os_str()), dir.path());
        assert!(found.to_string_lossy().eq_ignore_ascii_case(&dir.path().join("tool.cmd").to_string_lossy()), "{found:?}");
    }

}
