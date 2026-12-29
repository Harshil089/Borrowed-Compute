//! Runs each job on Windows inside its own AppContainer, the Windows counterpart of the
//! Seatbelt profile in `sandbox.rs`, and inside a Job Object.
//!
//! An AppContainer process is denied by default: it reads only what grants access to its
//! own SID, to one of its capabilities, or to "ALL APPLICATION PACKAGES". So a job:
//! - reads and writes its own workspace, which grants its SID full access. Each job gets
//!   a fresh AppContainer, so jobs cannot read each other's workspaces either;
//! - reads and runs the system folders and Program Files, which Windows opens to all
//!   application packages;
//! - reads and runs the toolchains inside the user's profile (rustup, nvm, Scoop and
//!   similar, plus every PATH folder inside the profile), which grant read and execute to
//!   the `borrowedComputeToolchains` capability every job carries;
//! - cannot read anything else of the owner's: Documents, .ssh, browser profiles.
//!
//! Network: owner jobs reach the internet and the local network; a guest's job (someone
//! on another account) reaches the internet only. AppContainers cannot reach this PC's
//! localhost at all, so the owner's local services, and the built-in cloud, are out of
//! reach. The same rule keeps the agent from reaching a job's own server, so a forwarded
//! connection goes through a relay process started inside the job's AppContainer
//! ([`JobHandle::relay`]), which talks to the server over loopback inside the container
//! and to the agent over pipes.
//!
//! The Job Object kills every process the job started when it ends, and reports the CPU
//! time and peak memory the job used. `BC_NO_SANDBOX=1` on the agent turns the
//! AppContainer off for debugging; the Job Object stays.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::mem::{size_of, size_of_val, zeroed};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{
    DuplicateHandle, LocalFree, RtlNtStatusToDosError, SetHandleInformation, DUPLICATE_SAME_ACCESS, STILL_ACTIVE, HANDLE, HANDLE_FLAG_INHERIT,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW, SetEntriesInAclW, SetNamedSecurityInfoW, EXPLICIT_ACCESS_W, GRANT_ACCESS,
    NO_MULTIPLE_TRUSTEE, SE_FILE_OBJECT, TRUSTEE_IS_SID, TRUSTEE_IS_WELL_KNOWN_GROUP, TRUSTEE_W,
};
use windows_sys::Win32::Security::Isolation::{CreateAppContainerProfile, DeleteAppContainerProfile};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCP6TABLE_OWNER_PID, MIB_TCPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
};
use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};
use windows_sys::Win32::Security::{
    CreateWellKnownSid, DeriveCapabilitySidsFromName, DuplicateTokenEx, ImpersonateLoggedOnUser, RevertToSelf,
    GetLengthSid, GetTokenInformation, SecurityImpersonation, TokenImpersonation, TokenStatistics, TOKEN_STATISTICS, TOKEN_DUPLICATE, TOKEN_IMPERSONATE, TOKEN_QUERY, EqualSid, FreeSid, GetAce, GetSecurityDescriptorControl,
    InitializeSecurityDescriptor, SetFileSecurityW, SetSecurityDescriptorControl, SetSecurityDescriptorDacl,
    WinBuiltinAnyPackageSid, WinCapabilityInternetClientSid, WinCapabilityPrivateNetworkClientServerSid,
    ACCESS_ALLOWED_ACE, ACL, DACL_SECURITY_INFORMATION, NO_INHERITANCE, PSID, SECURITY_ATTRIBUTES, SECURITY_CAPABILITIES,
    SECURITY_DESCRIPTOR, SECURITY_MAX_SID_SIZE, SID_AND_ATTRIBUTES, SUB_CONTAINERS_AND_OBJECTS_INHERIT,
    WELL_KNOWN_SID_TYPE,
};
use windows_sys::Win32::Storage::FileSystem::{
    QueryDosDeviceW,
    FILE_ALL_ACCESS, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JobObjectBasicAccountingInformation, JobObjectBasicProcessIdList,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Registry::{
    RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, CreateProcessWithLogonW, DeleteProcThreadAttributeList, GetCurrentProcess, GetExitCodeProcess, GetProcessId, InitializeProcThreadAttributeList,
    OpenProcessToken, ResumeThread, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject, CREATE_NO_WINDOW,
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, INFINITE,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION, LOGON_NETCREDENTIALS_ONLY,
    PROCESS_DUP_HANDLE, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW,
};

/// `SE_GROUP_ENABLED`, which windows-sys keeps in a module of its own.
const SE_GROUP_ENABLED: u32 = 4;
// ACE and security descriptor constants windows-sys spreads over other modules.
const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
const INHERIT_ONLY_ACE: u8 = 8;
const SECURITY_DESCRIPTOR_REVISION: u32 = 1;
const SE_DACL_AUTO_INHERITED: u16 = 0x0400;
const SE_DACL_PROTECTED: u16 = 0x1000;
const GENERIC_ALL: u32 = 0x1000_0000;
const GENERIC_EXECUTE: u32 = 0x2000_0000;
const GENERIC_READ: u32 = 0x8000_0000;

/// The argument that makes the agent's own program a relay ([`relay_main`]).
pub const RELAY_ARG: &str = "--bc-relay";
/// The argument that makes it a job's launcher ([`Devices`]), and where its order is.
pub const LAUNCH_ARG: &str = "--bc-launch";
const LAUNCH_ORDER: &str = "SIDLE_LAUNCH_ORDER";
/// The arguments for the one-time setup that needs an administrator ([`setup`]).
pub const SETUP_ARG: &str = "--bc-setup";
pub const SETUP_CHECK_ARG: &str = "--bc-setup-check";
/// The firewall rule [`setup`] adds for the app.
const FIREWALL_RULE: &str = "Borrowed Compute";

/// The capability every job carries, which the toolchain folders grant read and execute.
const TOOLCHAIN_CAPABILITY: &str = "borrowedComputeToolchains";

/// Toolchain folders inside the user's profile, relative to `%USERPROFILE%`.
const PROFILE_TOOLCHAINS: &[&str] = &[".rustup", ".cargo\\bin", ".bun", ".deno", "go\\bin", "scoop"];
/// Relative to `%LOCALAPPDATA%`: per-user installs of Python, Node and the like.
const LOCAL_TOOLCHAINS: &[&str] = &["Programs", "Volta", "fnm", "nvm", "uv\\python"];
/// Relative to `%APPDATA%`: nvm-windows and npm's global commands.
const ROAMING_TOOLCHAINS: &[&str] = &["nvm", "npm"];

/// How confined the job is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confinement {
    /// No AppContainer (`BC_NO_SANDBOX=1`).
    Off,
    /// The owner's own devices: internet and local network.
    Owner,
    /// A guest: internet only.
    Guest,
}

impl Confinement {
    pub fn for_job(guest: bool) -> Self {
        if std::env::var_os("BC_NO_SANDBOX").is_some() {
            Confinement::Off
        } else if guest {
            Confinement::Guest
        } else {
            Confinement::Owner
        }
    }
}

/// A started job: its main process, its output, and the group that holds it.
pub struct Spawned {
    pub pid: u32,
    pub process: OwnedHandle,
    pub stdout: File,
    pub stderr: File,
    pub group: Group,
    /// Why the job has no Node, when it has none.
    pub no_node: Option<String>,
}

/// The job's Job Object and AppContainer. Dropping it kills every process of the job;
/// the AppContainer goes once no [`JobHandle`] needs it either.
pub struct Group {
    shared: Arc<Shared>,
}

struct Shared {
    job: OwnedHandle,
    container: Option<Container>,
    confinement: Confinement,
    ended: AtomicBool,
    /// `None` when Windows would not make one: the job runs, but `NUL` may be closed to it.
    devices: Option<Devices>,
}

/// A `NUL` and named pipes that work in the job.
///
/// Many Windows versions close `NUL` to every AppContainer, and allow one pipes only under
/// `\\.\pipe\LOCAL\`. Go, Python, cargo, ninja and cmd.exe use both by their usual names
/// and fail. Windows looks device names up per logon session first, so the job gets a
/// session of its own, in which `NUL` is a pipe to the agent, which reads what is written
/// and drops it, and `pipe` is the place it may use. (A file would do for `NUL` but for one
/// thing: cmd.exe opens it so that nobody else can at the same time.) Every program the job starts is in that session; no other program is.
///
/// The session is made by starting this program again with "network credentials only" (the
/// same user, made-up credentials for other computers). That copy, the launcher, starts the
/// job's program, which is how the program gets into the session, and exits. The session
/// lasts as long as the job has a process in it.
struct Devices {
    nul: Vec<tokio::task::AbortHandle>,
    /// The names, which last as long as these are open.
    _links: Vec<OwnedHandle>,
    drives: JobDrives,
}

/// Drive letters of the job's own: one for its workspace, one for the tools Sidle keeps.
///
/// cmd.exe, compilers and runtimes list every folder above the one they work in, which for
/// a folder deep in the owner's profile a job may not. On a drive that starts at the job
/// there is nothing above. Only the job's session has these letters.
struct JobDrives(Vec<JobDrive>);

struct JobDrive {
    letter: String,
    /// The folder as a device path.
    target: String,
    /// The ways the folder may be spelled.
    folders: Vec<Vec<u16>>,
}

impl JobDrives {
    fn new(folders: &[&Path]) -> io::Result<Self> {
        let mut free = ('G'..='W').rev().map(|l| format!("{l}:")).filter(|l| device(l).is_none());
        let drives = folders.iter().map(|folder| {
            // `\\?\C:\…`, with long names.
            let full = std::fs::canonicalize(folder)?;
            let full = full.to_str().and_then(|p| p.strip_prefix(r"\\?\")).ok_or_else(|| io::Error::other("a folder on no drive"))?.to_string();
            let device = full.get(..2).and_then(device).ok_or_else(|| io::Error::other("a folder on no drive"))?;
            Ok(JobDrive {
                letter: free.next().ok_or_else(|| io::Error::other("no drive letter is free"))?,
                target: format!("{device}{}", &full[2..]),
                folders: vec![full.encode_utf16().collect(), folder.as_os_str().encode_wide().collect()],
            })
        });
        drives.collect::<io::Result<_>>().map(JobDrives)
    }

    /// `text` with every mention of a folder as the job sees it.
    fn seen(&self, text: &[u16]) -> Vec<u16> {
        let plain = |c: u16| if c == b'/' as u16 { b'\\' as u16 } else if c < 128 { (c as u8).to_ascii_lowercase() as u16 } else { c };
        let mut out = Vec::with_capacity(text.len());
        let mut at = 0;
        'next: while at < text.len() {
            for drive in &self.0 {
                for folder in &drive.folders {
                    let rest = &text[at..];
                    if rest.len() < folder.len() || !rest.iter().zip(folder).all(|(a, b)| plain(*a) == plain(*b)) {
                        continue;
                    }
                    let after = rest.get(folder.len()).copied();
                    let whole = after.is_none_or(|c| c == 0 || "\\/\";' ".encode_utf16().any(|e| e == c));
                    if whole {
                        out.extend(drive.letter.encode_utf16());
                        // `W:` alone is the folder last used there, not its top.
                        if !after.is_some_and(|c| plain(c) == b'\\' as u16) {
                            out.push(b'\\' as u16);
                        }
                        at += folder.len();
                        continue 'next;
                    }
                }
            }
            out.push(text[at]);
            at += 1;
        }
        out
    }
}

/// The launcher, waiting to be told what to start.
struct Launcher {
    process: OwnedHandle,
    thread: OwnedHandle,
    order: PathBuf,
}

impl Launcher {
    fn new(job: &OwnedHandle, workspace: &Path) -> io::Result<Self> {
        let order = workspace.join("launch-order");
        let program = relay_program()?;
        let mut line = Vec::new();
        quote(program.as_os_str(), &mut line);
        // The program of the unit tests runs a test that does the same.
        let arguments = if cfg!(test) { "--exact sandbox_windows::tests::launcher" } else { LAUNCH_ARG };
        line.extend(format!(" {arguments}\0").encode_utf16());
        let program = wide(program.as_os_str());
        let environment = environment_block(&[(LAUNCH_ORDER.into(), order.clone().into_os_string())]);
        let [user, domain, password] = ["sidle", ".", "none"].map(|s| wide(OsStr::new(s)));
        // SAFETY: plain data, with its size set below.
        let mut startup: STARTUPINFOW = unsafe { zeroed() };
        startup.cb = size_of::<STARTUPINFOW>() as u32;
        // Windows starts its service for this on first use, and turns away whoever asks
        // while it does.
        let mut tries = 0;
        let info = loop {
            // SAFETY: plain data for output.
            let mut info: PROCESS_INFORMATION = unsafe { zeroed() };
            // SAFETY: NUL-terminated strings, a mutable command line, a double-NUL-terminated
            // environment, and output space.
            let started = check(unsafe {
                CreateProcessWithLogonW(
                    user.as_ptr(), domain.as_ptr(), password.as_ptr(), LOGON_NETCREDENTIALS_ONLY, program.as_ptr(), line.as_mut_ptr(),
                    CREATE_SUSPENDED | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT, environment.as_ptr() as _, null(), &startup, &mut info,
                )
            });
            match started {
                Ok(()) => break info,
                Err(e) if tries == 20 => return Err(e),
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(100)),
            }
            tries += 1;
        };
        // SAFETY: fresh handles that we now own.
        let (process, thread) = unsafe { (OwnedHandle::from_raw_handle(info.hProcess), OwnedHandle::from_raw_handle(info.hThread)) };
        let launcher = Launcher { process, thread, order };
        // It and what it starts die with the job, even if the agent crashes.
        // SAFETY: valid handles.
        check(unsafe { AssignProcessToJobObject(job.as_raw_handle(), launcher.process.as_raw_handle()) })?;
        Ok(launcher)
    }

    /// Has `program` started, not yet running, in the launcher's session.
    fn start(&self, mut program: Program) -> io::Result<OwnedHandle> {
        let there = |handle: HANDLE, access: u32, inherit: bool, options: u32| -> io::Result<usize> {
            let mut copy = null_mut();
            // SAFETY: valid handles and output space.
            check(unsafe { DuplicateHandle(GetCurrentProcess(), handle, self.process.as_raw_handle(), &mut copy, access, inherit as BOOL, options) })?;
            Ok(copy as usize)
        };
        for h in &mut program.stdio {
            *h = there(*h as HANDLE, 0, true, DUPLICATE_SAME_ACCESS)?;
        }
        // SAFETY: this process's own handle, always valid.
        program.agent = there(unsafe { GetCurrentProcess() }, PROCESS_DUP_HANDLE, false, 0)?;
        std::fs::write(&self.order, serde_json::to_vec(&program)?)?;
        // SAFETY: valid handles.
        let code = unsafe {
            ResumeThread(self.thread.as_raw_handle());
            WaitForSingleObject(self.process.as_raw_handle(), 30_000);
            let mut code = 0;
            check(GetExitCodeProcess(self.process.as_raw_handle(), &mut code))?;
            code
        };
        // It holds this process's environment, which is not the job's to read.
        let _ = std::fs::remove_file(&self.order);
        match code {
            0 => Err(io::Error::other("the launcher started nothing")),
            // SAFETY: a handle the launcher put in this process for us.
            c if c % 4 == 0 => Ok(unsafe { OwnedHandle::from_raw_handle(c as usize as HANDLE) }),
            c if c == STILL_ACTIVE as u32 => Err(io::Error::other("the launcher did not answer")),
            c => Err(io::Error::from_raw_os_error((c >> 1) as i32)),
        }
    }
}

impl Drop for Launcher {
    fn drop(&mut self) {
        // SAFETY: a valid process handle; it has normally exited by now.
        unsafe { TerminateProcess(self.process.as_raw_handle(), 0) };
    }
}

/// The launcher's side: starts what the order names and exits with the number of a handle
/// to it in the agent (always a multiple of 4), or with an odd number that says what
/// Windows refused.
fn launcher_main() -> i32 {
    let run = || -> io::Result<i32> {
        let order = std::env::var_os(LAUNCH_ORDER).ok_or_else(|| io::Error::other("no order"))?;
        let program: Program = serde_json::from_slice(&std::fs::read(order)?)?;
        let agent = program.agent as HANDLE;
        let (_, process, _thread) = create(program)?;
        let mut there = null_mut();
        // SAFETY: valid handles and output space.
        check(unsafe { DuplicateHandle(GetCurrentProcess(), process.as_raw_handle(), agent, &mut there, 0, 0, DUPLICATE_SAME_ACCESS) })?;
        Ok(there as usize as i32)
    };
    run().unwrap_or_else(|e| e.raw_os_error().unwrap_or(1) << 1 | 1)
}

impl Devices {
    fn new(launcher: &Launcher, container: &Container, drives: JobDrives) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = format!("sidle-null-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let nul = Self::null_device(&name, container)?;
        // Dropped with everything it holds if a name cannot be made.
        let mut devices = Devices { nul, _links: Vec::new(), drives };
        let names = session_names(&launcher.process)?;
        devices._links.push(link(&names, "NUL", &format!("\\Device\\NamedPipe\\{name}"))?);
        devices._links.push(link(&names, "PIPE", "\\Device\\NamedPipe\\LOCAL")?);
        for drive in &devices.drives.0 {
            devices._links.push(link(&names, &drive.letter, &drive.target)?);
        }
        Ok(devices)
    }

    /// Answers whoever opens the pipe: writes are read and dropped, reads find the end.
    fn null_device(name: &str, container: &Container) -> io::Result<Vec<tokio::task::AbortHandle>> {
        use tokio::net::windows::named_pipe::{NamedPipeServer, PipeMode, ServerOptions};
        /// Programs that can open it in the same moment; each is replaced at once.
        const WAITING: usize = 24;

        let runtime = tokio::runtime::Handle::try_current().map_err(io::Error::other)?;
        let _inside = runtime.enter();
        let path = format!("\\\\.\\pipe\\{name}");
        let mut text = null_mut();
        // SAFETY: a valid SID and output space; the string is copied and freed.
        let sid = unsafe {
            check(ConvertSidToStringSidW(container.sid, &mut text))?;
            let length = (0..).take_while(|i| *text.add(*i) != 0).count();
            let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
            LocalFree(text as _);
            sid
        };
        // The owner and this job, which runs at low integrity.
        let sddl = format!("D:(A;;FA;;;OW)(A;;FRFW;;;{sid})S:(ML;;NW;;;LW)");
        let open = move |first: bool| -> io::Result<NamedPipeServer> {
            let mut security = null_mut();
            let sddl = wide(OsStr::new(&sddl));
            // SAFETY: a NUL-terminated string and output space; freed below.
            check(unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SECURITY_DESCRIPTOR_REVISION, &mut security, null_mut()) })?;
            let mut attributes = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: security, bInheritHandle: 0 };
            // SAFETY: valid attributes for the length of the call.
            let made = unsafe {
                ServerOptions::new().pipe_mode(PipeMode::Message).first_pipe_instance(first).in_buffer_size(4096).out_buffer_size(64)
                    .create_with_security_attributes_raw(&path, &mut attributes as *mut _ as _)
            };
            unsafe { LocalFree(security as _) };
            made
        };
        let serve = |mut pipe: NamedPipeServer, open: std::sync::Arc<dyn Fn(bool) -> io::Result<NamedPipeServer> + Send + Sync>| async move {
            loop {
                if pipe.connect().await.is_ok() {
                    // The next one waits before this one is served.
                    let next = open(false);
                    let mut one = std::mem::replace(&mut pipe, match next {
                        Ok(next) => next,
                        Err(_) => return,
                    });
                    tokio::spawn(async move {
                        // An empty message is how a pipe says "end of file", once per read.
                        for _ in 0..8 {
                            let _ = one.try_write(&[]);
                        }
                        let mut buffer = [0u8; 4096];
                        while tokio::io::AsyncReadExt::read(&mut one, &mut buffer).await.is_ok_and(|n| n > 0) {}
                    });
                } else {
                    let _ = pipe.disconnect();
                }
            }
        };
        let open: std::sync::Arc<dyn Fn(bool) -> io::Result<NamedPipeServer> + Send + Sync> = Arc::new(open);
        let pipes = (0..WAITING).map(|i| open(i == 0)).collect::<io::Result<Vec<_>>>()?;
        Ok(pipes.into_iter().map(|p| runtime.spawn(serve(p, open.clone())).abort_handle()).collect())
    }
}

impl Drop for Devices {
    fn drop(&mut self) {
        self.nul.iter().for_each(|t| t.abort());
    }
}

#[repr(C)]
struct NtName {
    length: u16,
    capacity: u16,
    text: *const u16,
}

impl NtName {
    fn new(text: &[u16]) -> Self {
        let length = (text.len() * 2) as u16;
        NtName { length, capacity: length, text: text.as_ptr() }
    }
}

#[repr(C)]
struct NtObject {
    size: u32,
    root: HANDLE,
    name: *const NtName,
    attributes: u32,
    security: *const core::ffi::c_void,
    quality: *const core::ffi::c_void,
}

const OBJ_CASE_INSENSITIVE: u32 = 0x40;
const DIRECTORY_QUERY: u32 = 1;
const DIRECTORY_TRAVERSE: u32 = 2;
const DIRECTORY_CREATE_OBJECT: u32 = 4;
const SYMBOLIC_LINK_QUERY: u32 = 1;

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtResumeProcess(process: HANDLE) -> i32;
    fn NtOpenDirectoryObject(handle: *mut HANDLE, access: u32, object: *const NtObject) -> i32;
    fn NtCreateSymbolicLinkObject(handle: *mut HANDLE, access: u32, object: *const NtObject, target: *const NtName) -> i32;
}

fn check_nt(status: i32) -> io::Result<()> {
    // SAFETY: a plain conversion.
    if status < 0 { Err(io::Error::from_raw_os_error(unsafe { RtlNtStatusToDosError(status) } as i32)) } else { Ok(()) }
}

fn open_directory(name: &str, access: u32) -> io::Result<OwnedHandle> {
    let text: Vec<u16> = name.encode_utf16().collect();
    let name = NtName::new(&text);
    let object = NtObject { size: size_of::<NtObject>() as u32, root: null_mut(), name: &name, attributes: OBJ_CASE_INSENSITIVE, security: null(), quality: null() };
    let mut handle = null_mut();
    // SAFETY: output space, and an object description whose pointers outlive the call.
    check_nt(unsafe { NtOpenDirectoryObject(&mut handle, access, &object) })?;
    // SAFETY: a fresh handle that we now own.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// The directory of device names of the logon session `process` is in, found by that
/// session's number. Never through `DefineDosDevice`: asked by an administrator, it changes
/// `NUL` for the whole computer.
fn session_names(process: &OwnedHandle) -> io::Result<OwnedHandle> {
    let (mut token, mut own) = (null_mut(), null_mut());
    // SAFETY: valid handles, and output space for new ones, owned right after.
    let (token, own) = unsafe {
        check(OpenProcessToken(process.as_raw_handle(), TOKEN_DUPLICATE | TOKEN_IMPERSONATE | TOKEN_QUERY, &mut token))?;
        let token = OwnedHandle::from_raw_handle(token);
        check(DuplicateTokenEx(token.as_raw_handle(), TOKEN_IMPERSONATE | TOKEN_QUERY, null(), SecurityImpersonation, TokenImpersonation, &mut own))?;
        (token, OwnedHandle::from_raw_handle(own))
    };
    // SAFETY: plain data of the size passed.
    let mut about: TOKEN_STATISTICS = unsafe { zeroed() };
    let mut size = 0;
    check(unsafe { GetTokenInformation(token.as_raw_handle(), TokenStatistics, &mut about as *mut _ as _, size_of::<TOKEN_STATISTICS>() as u32, &mut size) })?;
    let session = about.AuthenticationId;
    let name = format!("\\Sessions\\0\\DosDevices\\{:08x}-{:08x}", session.HighPart, session.LowPart);
    // Windows makes the directory when the session first looks a device up.
    // SAFETY: a valid token; the thread always goes back to itself.
    unsafe {
        check(ImpersonateLoggedOnUser(own.as_raw_handle()))?;
        let _ = open_directory("\\??", DIRECTORY_QUERY);
        if RevertToSelf() == 0 {
            // A thread stuck as someone else must not go on.
            std::process::abort();
        }
    }
    open_directory(&name, DIRECTORY_CREATE_OBJECT | DIRECTORY_TRAVERSE)
}

/// Makes `name` in `directory` stand for `target`, for every program that may look there.
fn link(directory: &OwnedHandle, name: &str, target: &str) -> io::Result<OwnedHandle> {
    let sddl = wide(OsStr::new("D:(A;;GA;;;OW)(A;;GR;;;WD)(A;;GR;;;AC)"));
    let mut security = null_mut();
    // SAFETY: a NUL-terminated string and output space; freed below.
    check(unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SECURITY_DESCRIPTOR_REVISION, &mut security, null_mut()) })?;
    let text: Vec<u16> = name.encode_utf16().collect();
    let target: Vec<u16> = target.encode_utf16().collect();
    let (name, target) = (NtName::new(&text), NtName::new(&target));
    let object = NtObject { size: size_of::<NtObject>() as u32, root: directory.as_raw_handle(), name: &name, attributes: OBJ_CASE_INSENSITIVE, security, quality: null() };
    let mut handle = null_mut();
    // SAFETY: output space, and an object description whose pointers outlive the call.
    let made = check_nt(unsafe { NtCreateSymbolicLinkObject(&mut handle, SYMBOLIC_LINK_QUERY, &object, &target) });
    unsafe { LocalFree(security as _) };
    made?;
    // SAFETY: a fresh handle that we now own.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// What a device name stands for in the agent's own session.
pub(crate) fn device(name: &str) -> Option<String> {
    let mut target = [0u16; 1024];
    // SAFETY: a NUL-terminated name and a buffer of the size passed.
    let found = unsafe { QueryDosDeviceW(wide(OsStr::new(name)).as_ptr(), target.as_mut_ptr(), target.len() as u32) };
    (found != 0).then(|| String::from_utf16_lossy(target.split(|c| *c == 0).next().unwrap_or_default()))
}

/// `\Device\HarddiskVolume3|C:;…`, for `sidle-path.dll`.
fn drives() -> OsString {
    let letters = (b'A'..=b'Z').map(|l| format!("{}:", l as char));
    letters.filter_map(|name| Some(format!("{}|{name};", device(&name)?))).collect::<String>().into()
}

/// Lets jobs read `dir` and what is made in it.
pub fn open_for_jobs(dir: &Path) -> io::Result<()> {
    let capability = toolchain_capability().ok_or_else(|| io::Error::other("no toolchain capability"))?;
    grant(dir, capability, FILE_GENERIC_READ | FILE_GENERIC_EXECUTE)
}

impl Group {
    pub fn kill(&self) {
        self.shared.ended.store(true, Ordering::Relaxed);
        // SAFETY: a valid job handle; terminating an empty job is harmless.
        unsafe { TerminateJobObject(self.shared.job.as_raw_handle(), 1) };
    }

    /// CPU time in user and kernel mode, in milliseconds, and peak committed memory in
    /// bytes, over every process the job ran.
    pub fn usage(&self) -> Option<(u64, u64, u64)> {
        // SAFETY: plain-data structs that the query fills in, with their exact sizes.
        unsafe {
            let mut times: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = zeroed();
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
            let job = self.shared.job.as_raw_handle();
            let ok = QueryInformationJobObject(
                job,
                JobObjectBasicAccountingInformation,
                &mut times as *mut _ as _,
                size_of_val(&times) as u32,
                null_mut(),
            ) != 0
                && QueryInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    &mut limits as *mut _ as _,
                    size_of_val(&limits) as u32,
                    null_mut(),
                ) != 0;
            // Job times count 100-nanosecond ticks.
            let ms = |ticks: i64| ticks.max(0) as u64 / 10_000;
            ok.then(|| (ms(times.TotalUserTime), ms(times.TotalKernelTime), limits.PeakJobMemoryUsed as u64))
        }
    }

    /// A handle for reaching into the running job: its ports, and relays to them.
    pub fn handle(&self) -> JobHandle {
        JobHandle(self.shared.clone())
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Reaches into a running job from outside: which ports it listens on, and connections to
/// them through a relay inside its AppContainer.
#[derive(Clone)]
pub struct JobHandle(Arc<Shared>);

/// A relay process connected to one of the job's ports: write to `input` to send to the
/// server, read `output` for its replies. Closing `input` closes the connection's sending
/// side.
pub struct Relayed {
    pub input: File,
    pub output: File,
    pub process: OwnedHandle,
}

impl JobHandle {
    /// TCP ports any process of the job listens on.
    pub fn listening_ports(&self) -> Vec<u16> {
        let pids = self.pids();
        let mut ports: Vec<u16> = listeners().into_iter().filter(|(pid, _)| pids.contains(pid)).map(|(_, port)| port).collect();
        ports.sort_unstable();
        ports.dedup();
        ports
    }

    fn pids(&self) -> Vec<u32> {
        // Room for 4096 processes after the two counts.
        let mut buffer = vec![0usize; 4097];
        // SAFETY: the buffer is pointer-aligned and as large as the size passed.
        let ok = unsafe {
            QueryInformationJobObject(
                self.0.job.as_raw_handle(),
                JobObjectBasicProcessIdList,
                buffer.as_mut_ptr() as _,
                (buffer.len() * size_of::<usize>()) as u32,
                null_mut(),
            )
        };
        if ok == 0 {
            return Vec::new();
        }
        // SAFETY: the query filled in the list header and that many ids after it.
        unsafe {
            let list = buffer.as_ptr() as *const JOBOBJECT_BASIC_PROCESS_ID_LIST;
            let count = (*list).NumberOfProcessIdsInList as usize;
            std::slice::from_raw_parts((*list).ProcessIdList.as_ptr(), count).iter().map(|&p| p as u32).collect()
        }
    }

    /// Starts a relay to `port` inside the job's AppContainer. It answers one byte once it
    /// has connected, which this waits for, so a refused connection is an error here.
    pub fn relay(&self, port: u16) -> io::Result<Relayed> {
        if self.0.ended.load(Ordering::Relaxed) {
            return Err(io::Error::other("the job has ended"));
        }
        let program = relay_program()?;
        let (input_read, input_write) = pipe()?;
        let (output_read, output_write) = pipe()?;
        let errors = File::open("NUL")?;
        let mut line = Vec::new();
        quote(program.as_os_str(), &mut line);
        line.extend(format!(" {RELAY_ARG} {port}").encode_utf16());
        line.push(0);
        let cwd = std::env::temp_dir();
        let (_, process) = launch(
            &self.0,
            None,
            wide(program.as_os_str()),
            line,
            &cwd,
            environment_block(&[]),
            [input_read.as_raw_handle(), output_write.as_raw_handle(), errors.as_raw_handle()],
        )?;
        // Only the relay holds these ends now, so its exit closes the pipes.
        drop((input_read, output_write, errors));
        let mut output = File::from(output_read);
        let mut ready = [0u8];
        io::Read::read_exact(&mut output, &mut ready)
            .map_err(|_| io::Error::new(io::ErrorKind::ConnectionRefused, format!("nothing in the job accepts connections on port {port}")))?;
        Ok(Relayed { input: File::from(input_write), output, process })
    }
}

/// The program started as a relay: this program unless [`set_relay_program`] named
/// another. It must handle [`RELAY_ARG`] by calling [`relay_main`].
fn relay_program() -> io::Result<PathBuf> {
    let program = match RELAY_PROGRAM.lock().unwrap().clone() {
        Some(program) => program,
        None => std::env::current_exe()?,
    };
    // The AppContainer reads and runs only what is open to it.
    if let Some(capability) = toolchain_capability() {
        ensure_access(&program, capability, FILE_GENERIC_READ | FILE_GENERIC_EXECUTE)?;
    }
    Ok(program)
}

static RELAY_PROGRAM: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// Uses `program` as the relay instead of this program, for tests whose own program
/// cannot be one.
pub fn set_relay_program(program: PathBuf) {
    *RELAY_PROGRAM.lock().unwrap() = Some(program);
}

/// The relay's side, run inside the job's AppContainer: connects to `port` on loopback,
/// says so with one byte, then copies stdin to the connection and the connection to
/// stdout until both sides are done.
pub fn relay_main(port: u16) -> i32 {
    use std::io::{Read, Write};
    let Ok(tcp) = std::net::TcpStream::connect(("127.0.0.1", port)).or_else(|_| std::net::TcpStream::connect(("::1", port))) else {
        return 1;
    };
    let _ = tcp.set_nodelay(true);
    let mut stdout = io::stdout().lock();
    if stdout.write_all(&[1]).and_then(|_| stdout.flush()).is_err() {
        return 1;
    }
    let Ok(mut sending) = tcp.try_clone() else { return 1 };
    let upstream = std::thread::spawn(move || {
        let _ = io::copy(&mut io::stdin().lock(), &mut sending);
        let _ = sending.shutdown(std::net::Shutdown::Write);
    });
    let mut buffer = [0u8; 16 * 1024];
    let mut tcp = tcp;
    loop {
        match tcp.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if stdout.write_all(&buffer[..n]).and_then(|_| stdout.flush()).is_err() {
                    break;
                }
            }
        }
    }
    drop(stdout);
    let _ = upstream.join();
    0
}

/// Every listening TCP socket on this PC, IPv4 and IPv6, as (process id, port).
fn listeners() -> Vec<(u32, u16)> {
    let mut found = Vec::new();
    for family in [AF_INET, AF_INET6] {
        let mut size = 0u32;
        let mut buffer: Vec<u32> = Vec::new();
        // The table can grow between asking its size and reading it.
        for _ in 0..4 {
            // SAFETY: the buffer holds `size` bytes, as passed.
            let err = unsafe {
                GetExtendedTcpTable(buffer.as_mut_ptr() as _, &mut size, 0, family as u32, TCP_TABLE_OWNER_PID_LISTENER, 0)
            };
            if err == 0 {
                break;
            }
            buffer = vec![0u32; (size as usize).div_ceil(4)];
            size = (buffer.len() * 4) as u32;
        }
        if buffer.is_empty() {
            continue;
        }
        let port = |raw: u32| u16::from_be(raw as u16);
        // SAFETY: a table the call filled in, with as many rows as its count says.
        unsafe {
            if family == AF_INET {
                let table = buffer.as_ptr() as *const MIB_TCPTABLE_OWNER_PID;
                let rows = std::slice::from_raw_parts((*table).table.as_ptr(), (*table).dwNumEntries as usize);
                found.extend(rows.iter().map(|r| (r.dwOwningPid, port(r.dwLocalPort))));
            } else {
                let table = buffer.as_ptr() as *const MIB_TCP6TABLE_OWNER_PID;
                let rows = std::slice::from_raw_parts((*table).table.as_ptr(), (*table).dwNumEntries as usize);
                found.extend(rows.iter().map(|r| (r.dwOwningPid, port(r.dwLocalPort))));
            }
        }
    }
    found
}

/// Waits for the process to end and returns its exit code.
pub fn wait(process: &OwnedHandle) -> io::Result<u32> {
    // SAFETY: a valid process handle we own.
    unsafe {
        WaitForSingleObject(process.as_raw_handle(), INFINITE);
        let mut code = 0;
        check(GetExitCodeProcess(process.as_raw_handle(), &mut code))?;
        Ok(code)
    }
}

/// Does what the first job would otherwise wait for: opens the toolchains to jobs and makes
/// their copy of Node.
pub fn prepare(work_root: &Path) {
    let (Some(toolchains), Some(path)) = (toolchain_capability(), current_path()) else { return };
    if let Err(e) = std::fs::create_dir_all(work_root) {
        return eprintln!("could not make {}: {e}", work_root.display());
    }
    grant_toolchains(toolchains, work_root);
    // Where versions before 0.3.58.16 kept Node.
    for old in std::fs::read_dir(work_root).into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(".node-")) {
        let _ = std::fs::remove_dir_all(old.path());
    }
    let share = |dir: &Path| grant(dir, toolchains, FILE_GENERIC_READ | FILE_GENERIC_EXECUTE);
    let made = crate::tools::root().map_err(|e| e.to_string()).and_then(|tools| crate::job_node::folder(&tools, &path, share));
    if let Err(why) = made {
        eprintln!("{why}");
    }
}

/// Starts `program` with `args` in `cwd`, confined to `workspace`. `env` adds to and
/// overrides the agent's own environment.
pub fn spawn(
    program: &Path,
    args: &[String],
    cwd: &Path,
    env: &[(OsString, OsString)],
    workspace: &Path,
    confinement: Confinement,
) -> io::Result<Spawned> {
    let job = new_job()?;
    let container = match confinement {
        Confinement::Off => None,
        _ => {
            let container = Container::create()?;
            grant(workspace, container.sid, FILE_ALL_ACCESS)?;
            Some(container)
        }
    };
    // Windows points a contained program's TEMP and TMP at this folder, under the
    // LOCALAPPDATA it is given, and makes it only in the owner's own.
    if let (Some(container), Some((_, local))) = (&container, env.iter().rev().find(|(k, _)| k.eq_ignore_ascii_case("LOCALAPPDATA"))) {
        let name = String::from_utf16_lossy(&container.name);
        std::fs::create_dir_all(Path::new(local).join("Packages").join(name.trim_end_matches('\0')).join("AC").join("Temp"))?;
    }
    let session = container.as_ref().map(|container| {
        let launcher = Launcher::new(&job, workspace)?;
        let drives = JobDrives::new(&[workspace, &crate::tools::root()?])?;
        Devices::new(&launcher, container, drives).map(|devices| (launcher, devices))
    });
    let (launcher, devices) = match session {
        Some(Ok((launcher, devices))) => (Some(launcher), Some(devices)),
        Some(Err(e)) => {
            eprintln!("the job has no devices of its own: {e}");
            (None, None)
        }
        None => (None, None),
    };
    let shared = Arc::new(Shared { job, container, confinement, ended: AtomicBool::new(false), devices });

    let mut path = env.iter().rev().find(|(k, _)| k.eq_ignore_ascii_case("PATH")).map(|(_, v)| v.clone()).or_else(|| std::env::var_os("PATH"));
    let mut paths_resolve = true;
    let mut preload = None;
    let mut no_node = None;
    let mut env = env.to_vec();
    let mut program = program.to_path_buf();
    if let Some(toolchains) = toolchain_capability() {
        let work_root = workspace.parent().unwrap_or(workspace);
        grant_toolchains(toolchains, work_root);
        let share = |dir: &Path| grant(dir, toolchains, FILE_GENERIC_READ | FILE_GENERIC_EXECUTE);
        let tools = crate::tools::root()?;
        let node = match path.as_deref().filter(|_| confinement != Confinement::Off).map(|p| crate::job_node::folder(&tools, p, share)) {
            Some(Err(why)) => {
                no_node = Some(why);
                None
            }
            found => found.and_then(Result::ok),
        };
        if let (Some(node), Some(old)) = (node, &path) {
            let first = std::iter::once(node.clone()).chain(std::env::split_paths(old));
            if let Ok(new) = std::env::join_paths(first) {
                // `node`, `npm` and the rest of Node's folder, found in the installed one.
                let from_node = program.parent().is_some_and(|d| d.join("node.exe").is_file());
                if let Some(own) = program.file_name().map(|n| node.join(n)).filter(|p| from_node && p.is_file()) {
                    program = own;
                }
                env.push(("PATH".into(), new.clone()));
                path = Some(new);
            }
        }
        preload = crate::job_node::preload(&tools, share).inspect_err(|e| eprintln!("could not write the script for Node jobs: {e}")).ok();
        paths_resolve = open_folder_attributes(toolchains, &resolved_folders(workspace, path.as_deref())).is_empty();
    }

    // Output pipes, and NUL for input.
    let (stdout_read, stdout_write) = pipe()?;
    let (stderr_read, stderr_write) = pipe()?;
    let stdin = File::open("NUL")?;

    let (application, command_line) = command_line(&program, args, cwd, path.as_deref());
    if confinement != Confinement::Off {
        env.push(("NODE_OPTIONS".into(), node_options(&env, paths_resolve, preload.as_deref())));
        // Windows does not let an AppContainer create junctions, which pnpm links every
        // package with; its hoisted layout copies packages into place like npm instead.
        env.push(("npm_config_node_linker".into(), "hoisted".into()));
        env.push(("SIDLE_DRIVES".into(), drives()));
    }
    // From here on, everything the job is told is in terms of its own drives.
    let mut cwd = cwd.to_path_buf();
    let (mut application, mut command_line) = (application, command_line);
    if let Some(drives) = shared.devices.as_ref().map(|d| &d.drives) {
        let seen = |s: &OsStr| OsString::from_wide(&drives.seen(&s.encode_wide().collect::<Vec<_>>()));
        for (_, value) in &mut env {
            *value = seen(value);
        }
        let own: String = drives.0.iter().map(|d| format!("{}|{};", d.target, d.letter)).collect();
        env.push(("SIDLE_JOB_DRIVES".into(), own.into()));
        cwd = seen(cwd.as_os_str()).into();
        application = drives.seen(&application);
        command_line = drives.seen(&command_line);
    }
    let (pid, process) = launch(
        &shared,
        launcher,
        application,
        command_line,
        &cwd,
        environment_block(&env),
        [stdin.as_raw_handle(), stdout_write.as_raw_handle(), stderr_write.as_raw_handle()],
    )?;
    Ok(Spawned {
        pid,
        process,
        stdout: File::from(stdout_read),
        stderr: File::from(stderr_read),
        group: Group { shared },
        no_node,
    })
}

/// Starts a process inside the job: in its AppContainer with its capabilities, and in its
/// Job Object before it runs a single instruction, so nothing it starts escapes. `stdio`
/// is stdin, stdout and stderr; only these handles are inherited.
fn launch(
    shared: &Shared,
    launcher: Option<Launcher>,
    application: Vec<u16>,
    line: Vec<u16>,
    cwd: &Path,
    environment: Vec<u16>,
    stdio: [HANDLE; 3],
) -> io::Result<(u32, OwnedHandle)> {
    // SAFETY: a valid SID, of the length Windows says it has.
    let container = shared.container.as_ref().map(|c| unsafe { std::slice::from_raw_parts(c.sid as *const u8, GetLengthSid(c.sid) as usize).to_vec() });
    let program = Program {
        application, line, cwd: wide(cwd.as_os_str()), environment, container, stdio: stdio.map(|h| h as usize),
        local_network: shared.confinement == Confinement::Owner, agent: 0,
    };
    let (pid, process) = match launcher {
        Some(launcher) => {
            let process = launcher.start(program)?;
            // SAFETY: a valid process handle.
            (unsafe { GetProcessId(process.as_raw_handle()) }, process)
        }
        None => {
            for h in stdio {
                // SAFETY: valid handles the caller owns.
                check(unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) })?;
            }
            let (pid, process, _thread) = create(program)?;
            (pid, process)
        }
    };
    // What a program in the job starts is in it already.
    let mut inside = 0;
    // SAFETY: valid handles; the process has not run yet.
    let ready = unsafe {
        IsProcessInJob(process.as_raw_handle(), shared.job.as_raw_handle(), &mut inside);
        let joined = if inside != 0 { Ok(()) } else { check(AssignProcessToJobObject(shared.job.as_raw_handle(), process.as_raw_handle())) };
        joined.and_then(|()| check_nt(NtResumeProcess(process.as_raw_handle())))
    };
    if let Err(e) = ready {
        // SAFETY: a valid process handle.
        unsafe { TerminateProcess(process.as_raw_handle(), 1) };
        return Err(e);
    }
    Ok((pid, process))
}

/// What to start, as the agent tells the launcher. Strings are Windows' own, with their
/// ending; handles are numbers in the process that starts it.
#[derive(serde::Serialize, serde::Deserialize)]
struct Program {
    application: Vec<u16>,
    line: Vec<u16>,
    cwd: Vec<u16>,
    environment: Vec<u16>,
    /// The AppContainer's SID.
    container: Option<Vec<u8>>,
    local_network: bool,
    stdio: [usize; 3],
    /// The agent's own process, for the launcher to answer to.
    agent: usize,
}

/// Creates the program in its AppContainer, suspended.
fn create(mut program: Program) -> io::Result<(u32, OwnedHandle, OwnedHandle)> {
    let stdio = program.stdio.map(|h| h as HANDLE);
    // Capabilities, as SIDs in buffers that live until the process has started.
    let mut sid_buffers: Vec<[u8; SECURITY_MAX_SID_SIZE as usize]> = Vec::new();
    sid_buffers.push(well_known_sid(WinCapabilityInternetClientSid)?);
    if program.local_network {
        sid_buffers.push(well_known_sid(WinCapabilityPrivateNetworkClientServerSid)?);
    }
    let mut capabilities: Vec<SID_AND_ATTRIBUTES> = sid_buffers
        .iter_mut()
        .map(|b| SID_AND_ATTRIBUTES { Sid: b.as_mut_ptr() as PSID, Attributes: SE_GROUP_ENABLED })
        .collect();
    if let Some(toolchains) = toolchain_capability() {
        capabilities.push(SID_AND_ATTRIBUTES { Sid: toolchains, Attributes: SE_GROUP_ENABLED });
    }
    let security = SECURITY_CAPABILITIES {
        AppContainerSid: program.container.as_mut().map_or(null_mut(), |c| c.as_mut_ptr() as PSID),
        Capabilities: capabilities.as_mut_ptr(),
        CapabilityCount: capabilities.len() as u32,
        Reserved: 0,
    };

    let attributes = AttributeList::new(1 + program.container.is_some() as u32)?;
    attributes.set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, stdio.as_ptr() as _, size_of_val(&stdio))?;
    if program.container.is_some() {
        attributes.set(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, &security as *const _ as _, size_of_val(&security))?;
    }

    // SAFETY: STARTUPINFOEXW is plain data; every pointer in it outlives CreateProcessW.
    let mut startup: STARTUPINFOEXW = unsafe { zeroed() };
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = stdio[0];
    startup.StartupInfo.hStdOutput = stdio[1];
    startup.StartupInfo.hStdError = stdio[2];
    startup.lpAttributeList = attributes.ptr();

    // SAFETY: zeroed PROCESS_INFORMATION is valid output space.
    let mut info: PROCESS_INFORMATION = unsafe { zeroed() };
    // SAFETY: all strings are NUL-terminated wide strings, `line` is mutable as
    // CreateProcessW requires, and the environment block is double-NUL-terminated.
    check(unsafe {
        CreateProcessW(
            program.application.as_ptr(),
            program.line.as_mut_ptr(),
            null(),
            null(),
            1,
            CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW,
            program.environment.as_ptr() as _,
            program.cwd.as_ptr(),
            &startup.StartupInfo,
            &mut info,
        )
    })?;
    // SAFETY: CreateProcessW returned fresh handles that we now own.
    Ok(unsafe { (info.dwProcessId, OwnedHandle::from_raw_handle(info.hProcess), OwnedHandle::from_raw_handle(info.hThread)) })
}

/// A Job Object that kills its processes when its last handle closes.
fn new_job() -> io::Result<OwnedHandle> {
    // SAFETY: no security attributes and no name; the result is checked.
    let raw = unsafe { CreateJobObjectW(null(), null()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a fresh handle we own.
    let job = unsafe { OwnedHandle::from_raw_handle(raw) };
    // SAFETY: plain data, passed with its exact size.
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    check(unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            &limits as *const _ as _,
            size_of_val(&limits) as u32,
        )
    })?;
    Ok(job)
}

/// One job's AppContainer profile, deleted when dropped.
struct Container {
    name: Vec<u16>,
    sid: PSID,
}

// SAFETY: the SID is owned memory that nothing else frees or mutates.
unsafe impl Send for Container {}
unsafe impl Sync for Container {}

impl Container {
    fn create() -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = format!("BorrowedCompute.Job.{}.{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let name = wide(OsStr::new(&name));
        let mut sid = null_mut();
        // A profile left behind by a crashed agent with the same name is replaced.
        for _ in 0..2 {
            // SAFETY: NUL-terminated names, no capabilities; the SID comes back in `sid`.
            let hr = unsafe { CreateAppContainerProfile(name.as_ptr(), name.as_ptr(), name.as_ptr(), null(), 0, &mut sid) };
            if hr >= 0 {
                return Ok(Container { name, sid });
            }
            // HRESULT_FROM_WIN32(ERROR_ALREADY_EXISTS)
            if hr as u32 != 0x8007_00B7 {
                return Err(io::Error::other(format!("creating the job's AppContainer failed (0x{:08x})", hr as u32)));
            }
            // SAFETY: a NUL-terminated name.
            unsafe { DeleteAppContainerProfile(name.as_ptr()) };
        }
        Err(io::Error::other("creating the job's AppContainer failed: the name is taken"))
    }
}

impl Drop for Container {
    fn drop(&mut self) {
        // SAFETY: the SID came from CreateAppContainerProfile, which documents FreeSid.
        unsafe {
            FreeSid(self.sid);
            DeleteAppContainerProfile(self.name.as_ptr());
        }
    }
}

/// The toolchain capability's SID, derived once and kept for the agent's lifetime.
fn toolchain_capability() -> Option<PSID> {
    static SID: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    let sid = SID.get_or_init(|| {
        let name = wide(OsStr::new(TOOLCHAIN_CAPABILITY));
        let (mut groups, mut group_count, mut sids, mut count) = (null_mut(), 0, null_mut(), 0);
        // SAFETY: output pointers to locals; the arrays and SIDs are LocalAlloc'd and kept.
        let ok = unsafe { DeriveCapabilitySidsFromName(name.as_ptr(), &mut groups, &mut group_count, &mut sids, &mut count) };
        if ok == 0 || count == 0 {
            eprintln!("could not derive the toolchain capability: {}", io::Error::last_os_error());
            return None;
        }
        // SAFETY: `sids` holds `count` SIDs.
        Some(unsafe { *sids } as usize)
    });
    sid.map(|s| s as PSID)
}

/// A string from the registry, with its `%NAME%` parts filled in from the environment
/// stored beside it, else from this process's own.
fn environment_value(root: HKEY, name: &str, expand: bool) -> Option<String> {
    let key = if root == HKEY_LOCAL_MACHINE { "SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment" } else { "Environment" };
    let (key, value) = (wide(OsStr::new(key)), wide(OsStr::new(name)));
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND;
    let mut bytes = 0u32;
    // SAFETY: NUL-terminated names; the first call only asks for the size.
    if unsafe { RegGetValueW(root, key.as_ptr(), value.as_ptr(), flags, null_mut(), null_mut(), &mut bytes) } != 0 {
        return None;
    }
    let mut buffer = vec![0u16; bytes as usize / 2 + 1];
    bytes = size_of_val(buffer.as_slice()) as u32;
    // SAFETY: a buffer of `bytes` bytes.
    if unsafe { RegGetValueW(root, key.as_ptr(), value.as_ptr(), flags, null_mut(), buffer.as_mut_ptr() as _, &mut bytes) } != 0 {
        return None;
    }
    let text = String::from_utf16_lossy(&buffer[..buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len())]);
    if !expand {
        return Some(text);
    }
    let known = |n: &str| {
        environment_value(HKEY_CURRENT_USER, n, false).or_else(|| environment_value(HKEY_LOCAL_MACHINE, n, false)).filter(|v| !v.contains('%')).or_else(|| std::env::var(n).ok())
    };
    // Odd pieces between percent signs are names; an unknown one stays as it was.
    Some(text.split('%').enumerate().map(|(i, part)| if i % 2 == 1 { known(part).unwrap_or_else(|| format!("%{part}%")) } else { part.to_string() }).collect())
}

/// The PATH a program started now would get: this PC's and this user's, then anything else
/// this process has.
pub fn current_path() -> Option<OsString> {
    // A PC with nothing on it, for the tests.
    #[cfg(test)]
    if std::env::var_os("SIDLE_TEST_BARE").is_some() {
        let system = PathBuf::from(std::env::var_os("SystemRoot")?).join("System32");
        return std::env::join_paths([&system, &system.join("WindowsPowerShell").join("v1.0")]).ok();
    }
    let stored = [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER].map(|root| environment_value(root, "Path", true).unwrap_or_default());
    let own = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<PathBuf> = Vec::new();
    for dir in stored.iter().flat_map(std::env::split_paths).chain(std::env::split_paths(&own)) {
        if dir.is_absolute() && !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    if !dirs.iter().any(|d| d.join("node.exe").is_file()) {
        let stored = |n: &str| [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE].iter().find_map(|root| environment_value(*root, n, true));
        dirs.extend(crate::job_node::installed(|n| stored(n).map(OsString::from).or_else(|| std::env::var_os(n))));
    }
    std::env::join_paths(dirs).ok()
}

/// The PATH folders that hold installed programs, with the folders their links lead to:
/// nvm-windows, for one, puts a link outside the profile on PATH. Not Windows' own, which
/// every job can read, nor a folder that holds the user's profile.
fn program_dirs() -> Vec<PathBuf> {
    let Some(path) = current_path() else { return Vec::new() };
    let profile = std::env::var_os("USERPROFILE").map(PathBuf::from);
    let windows = std::env::var_os("SystemRoot").map(PathBuf::from);
    let mut all = Vec::new();
    for dir in std::env::split_paths(&path) {
        // canonicalize gives \\?\C:\…, which nothing else here compares equal to.
        let real = std::fs::canonicalize(&dir).ok().and_then(|d| Some(PathBuf::from(d.to_str()?.strip_prefix(r"\\?\")?))).filter(|d| d.is_absolute());
        all.extend(real.filter(|r| *r != dir));
        all.push(dir);
    }
    all.retain(|d| {
        // Not a drive itself.
        d.parent().is_some()
            && !windows.as_ref().is_some_and(|w| d.starts_with(w))
            && !profile.as_ref().is_some_and(|p| p.starts_with(d))
    });
    all
}

/// Whether jobs can already list, read and run what is in `dir`.
fn open_to_jobs(dir: &Path, capability: PSID) -> bool {
    let needed = FILE_GENERIC_READ | FILE_GENERIC_EXECUTE;
    rights(dir, capability) & needed == needed
}

/// The toolchain folders that exist on this PC: the fixed list, and every PATH folder that
/// holds programs, unless jobs can read it already, as they can most of Program Files.
fn toolchain_dirs() -> Vec<PathBuf> {
    let under = |var: &str, dirs: &[&str]| -> Vec<PathBuf> {
        std::env::var_os(var).map_or_else(Vec::new, |base| dirs.iter().map(|d| Path::new(&base).join(d)).collect())
    };
    let mut all = under("USERPROFILE", PROFILE_TOOLCHAINS);
    all.extend(under("LOCALAPPDATA", LOCAL_TOOLCHAINS));
    all.extend(under("APPDATA", ROAMING_TOOLCHAINS));
    let capability = toolchain_capability();
    all.extend(program_dirs().into_iter().filter(|d| !capability.is_some_and(|c| open_to_jobs(d, c))));
    all.retain(|d| d.is_dir());
    all.sort();
    all.dedup();
    all
}

/// Grants the toolchain capability read and execute on each toolchain folder, once:
/// granting a large folder such as `.rustup` walks every file in it, so the folders done
/// are listed in `.toolchains` under `work_root`, which jobs cannot read.
fn grant_toolchains(capability: PSID, work_root: &Path) {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _held = LOCK.lock();
    let marker = work_root.join(".toolchains");
    let done = std::fs::read_to_string(&marker).unwrap_or_default();
    let mut list = done.clone();
    for dir in toolchain_dirs() {
        let line = dir.to_string_lossy();
        if done.lines().any(|l| l == line) {
            continue;
        }
        match grant(&dir, capability, FILE_GENERIC_READ | FILE_GENERIC_EXECUTE) {
            Ok(()) => {
                list.push_str(&line);
                list.push('\n');
            }
            Err(e) => eprintln!("could not open {} to jobs: {e}", dir.display()),
        }
    }
    if list != done {
        let _ = std::fs::write(&marker, list);
    }
}

/// Adds an inheritable ACE granting `access` to `sid` on `path` and everything in it.
fn grant(path: &Path, sid: PSID, access: u32) -> io::Result<()> {
    let name = wide(path.as_os_str());
    let mut old: *mut ACL = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: NUL-terminated path, output pointers to locals; the descriptor is freed below
    // and `old` points into it.
    let err = unsafe {
        GetNamedSecurityInfoW(name.as_ptr(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, null_mut(), null_mut(), &mut old, null_mut(), &mut descriptor)
    };
    if err != 0 {
        return Err(io::Error::from_raw_os_error(err as i32));
    }
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: access,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: null_mut(),
            MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
            ptstrName: sid as _,
        },
    };
    let mut new: *mut ACL = null_mut();
    // SAFETY: one entry, the old ACL from above; the new ACL is LocalAlloc'd and freed below.
    let err = unsafe { SetEntriesInAclW(1, &entry, old, &mut new) };
    unsafe { LocalFree(descriptor) };
    if err != 0 {
        return Err(io::Error::from_raw_os_error(err as i32));
    }
    // SAFETY: NUL-terminated path and the ACL just built.
    let err = unsafe {
        SetNamedSecurityInfoW(name.as_ptr(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, null_mut(), null_mut(), new, null())
    };
    unsafe { LocalFree(new as _) };
    if err != 0 {
        return Err(io::Error::from_raw_os_error(err as i32));
    }
    Ok(())
}

/// The folders above which Node resolves paths in a job: the workspace, the toolchains,
/// and every PATH folder jobs can list.
fn resolved_folders(workspace: &Path, path: Option<&OsStr>) -> Vec<PathBuf> {
    let mut folders = vec![workspace.to_path_buf()];
    folders.extend(toolchain_dirs());
    if let (Some(path), Some(capability)) = (path, toolchain_capability()) {
        folders.extend(std::env::split_paths(path).filter(|d| rights(d, capability) & FILE_LIST_DIRECTORY != 0));
    }
    folders
}

/// Lets jobs read the attributes of every folder above `folders`, which Node's module
/// loader reads on its way to each file it loads (on Windows from `C:\` down). Only the
/// attributes: not a listing, not the files inside. Returns the folders this process may
/// not change, such as `C:\` and `C:\Users`, which need [`setup`] as an administrator.
fn open_folder_attributes(capability: PSID, folders: &[PathBuf]) -> Vec<PathBuf> {
    // Folders already open, so each job checks only what is new to it.
    static OPEN: std::sync::Mutex<std::collections::BTreeSet<PathBuf>> = std::sync::Mutex::new(std::collections::BTreeSet::new());
    let mut above: Vec<&Path> = folders.iter().flat_map(|f| f.ancestors().skip(1)).collect();
    above.retain(|d| d.exists());
    above.sort();
    above.dedup();
    let mut open = OPEN.lock().unwrap();
    let mut missing = Vec::new();
    for dir in above {
        if open.contains(dir) {
            continue;
        }
        match ensure_access(dir, capability, FILE_READ_ATTRIBUTES) {
            Ok(()) => {
                open.insert(dir.to_path_buf());
            }
            Err(_) => missing.push(dir.to_path_buf()),
        }
    }
    missing
}

/// Makes sure `capability` (or every application package) has `access` on `path` itself,
/// adding a non-inherited ACE if it lacks it. SetFileSecurityW changes this one object:
/// SetNamedSecurityInfoW would walk everything below, the whole drive for `C:\`.
fn ensure_access(path: &Path, capability: PSID, access: u32) -> io::Result<()> {
    if rights(path, capability) & access == access {
        return Ok(());
    }
    let name = wide(path.as_os_str());
    let mut old: *mut ACL = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: NUL-terminated path, output pointers to locals; the descriptor is freed below
    // and `old` points into it.
    let err = unsafe {
        GetNamedSecurityInfoW(name.as_ptr(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, null_mut(), null_mut(), &mut old, null_mut(), &mut descriptor)
    };
    if err != 0 {
        return Err(io::Error::from_raw_os_error(err as i32));
    }
    let (mut control, mut revision) = (0u16, 0u32);
    // SAFETY: the descriptor from above.
    unsafe { GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) };
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: access,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: NO_INHERITANCE,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: null_mut(),
            MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
            ptstrName: capability as _,
        },
    };
    let mut new: *mut ACL = null_mut();
    // SAFETY: one entry and the old ACL; the new ACL is LocalAlloc'd and freed below.
    let err = unsafe { SetEntriesInAclW(1, &entry, old, &mut new) };
    unsafe { LocalFree(descriptor) };
    if err != 0 {
        return Err(io::Error::from_raw_os_error(err as i32));
    }
    // SAFETY: an absolute descriptor on the stack pointing at the new ACL, both alive
    // until SetFileSecurityW returns.
    let result = unsafe {
        let mut sd: SECURITY_DESCRIPTOR = zeroed();
        let sd_ptr = &mut sd as *mut _ as _;
        let keep = SE_DACL_AUTO_INHERITED | SE_DACL_PROTECTED;
        let ok = InitializeSecurityDescriptor(sd_ptr, SECURITY_DESCRIPTOR_REVISION) != 0
            && SetSecurityDescriptorDacl(sd_ptr, 1, new, 0) != 0
            && SetSecurityDescriptorControl(sd_ptr, keep, control & keep) != 0
            && SetFileSecurityW(name.as_ptr(), DACL_SECURITY_INFORMATION, sd_ptr) != 0;
        let result = if ok { Ok(()) } else { Err(io::Error::last_os_error()) };
        LocalFree(new as _);
        result
    };
    result
}

/// What `capability` and "ALL APPLICATION PACKAGES" are allowed on `path` itself, from its
/// allow entries. AppContainer jobs get nothing from entries for Everyone or Users, so
/// only these two count.
fn rights(path: &Path, capability: PSID) -> u32 {
    let Ok(mut any_package) = well_known_sid(WinBuiltinAnyPackageSid) else { return 0 };
    let name = wide(path.as_os_str());
    let mut acl: *mut ACL = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: as in `grant`; `acl` points into the descriptor, freed at the end.
    let err = unsafe {
        GetNamedSecurityInfoW(name.as_ptr(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, null_mut(), null_mut(), &mut acl, null_mut(), &mut descriptor)
    };
    if err != 0 {
        return 0;
    }
    let mut mask = 0;
    // A null DACL allows everyone everything.
    if acl.is_null() {
        mask = FILE_ALL_ACCESS;
    } else {
        // SAFETY: each index is below the ACL's count; allow ACEs carry a SID at SidStart.
        unsafe {
            for i in 0..(*acl).AceCount as u32 {
                let mut ace = null_mut();
                if GetAce(acl, i, &mut ace) == 0 {
                    continue;
                }
                let ace = &*(ace as *const ACCESS_ALLOWED_ACE);
                if ace.Header.AceType != ACCESS_ALLOWED_ACE_TYPE || ace.Header.AceFlags & INHERIT_ONLY_ACE != 0 {
                    continue;
                }
                let sid = &ace.SidStart as *const u32 as PSID;
                if EqualSid(sid, capability) != 0 || EqualSid(sid, any_package.as_mut_ptr() as PSID) != 0 {
                    mask |= ace.Mask;
                }
            }
        }
    }
    unsafe { LocalFree(descriptor) };
    if mask & GENERIC_ALL != 0 {
        mask |= FILE_ALL_ACCESS;
    }
    if mask & GENERIC_READ != 0 {
        mask |= FILE_GENERIC_READ;
    }
    if mask & GENERIC_EXECUTE != 0 {
        mask |= FILE_GENERIC_EXECUTE;
    }
    mask
}

/// Whether [`setup`] still has something to do: folders only an administrator can open
/// to jobs, or the app's firewall rule.
pub fn setup_needed() -> bool {
    let Some(capability) = toolchain_capability() else { return false };
    !open_folder_attributes(capability, &setup_folders()).is_empty() || !closed_programs(capability).is_empty() || !firewall_rule_exists()
}

/// PATH folders jobs cannot read and this process may not open to them: Node in a Program
/// Files whose defaults were changed, or a folder an administrator made.
fn closed_programs(capability: PSID) -> Vec<PathBuf> {
    let access = FILE_GENERIC_READ | FILE_GENERIC_EXECUTE;
    program_dirs().into_iter().filter(|d| d.is_dir() && !open_to_jobs(d, capability) && grant(d, capability, access).is_err()).collect()
}

/// The one-time setup that needs an administrator, run elevated from the installer or when
/// lending is turned on: lets jobs read the attributes of the folders above the user's
/// profile and toolchains (`C:\`, `C:\Users`), so Node resolves paths in jobs the way it
/// does outside, symlinked packages included; and lets the app through the firewall on
/// private networks, so lending and nearby discovery work without a firewall prompt.
pub fn setup() -> io::Result<()> {
    let mut failed = Vec::new();
    if let Some(capability) = toolchain_capability() {
        failed = closed_programs(capability);
        failed.extend(open_folder_attributes(capability, &setup_folders()));
    }
    let program = std::env::current_exe()?;
    let netsh = |args: &[&str]| {
        std::process::Command::new("netsh").args(["advfirewall", "firewall"]).args(args).creation_flags(CREATE_NO_WINDOW).output()
    };
    let name = format!("name={FIREWALL_RULE}");
    // Replaced, so a rule for an older install path does not linger.
    let _ = netsh(&["delete", "rule", &name]);
    let added = netsh(&["add", "rule", &name, "dir=in", "action=allow", &format!("program={}", program.display()), "enable=yes", "profile=private,domain"])?;
    if !added.status.success() {
        return Err(io::Error::other(format!("adding the firewall rule failed: {}", String::from_utf8_lossy(&added.stdout).trim())));
    }
    if !failed.is_empty() {
        return Err(io::Error::other(format!("could not open {} to jobs", failed[0].display())));
    }
    Ok(())
}

/// The folders whose parents [`setup`] opens: the profile, where workspaces and per-user
/// toolchains live, and the toolchains wherever they are.
fn setup_folders() -> Vec<PathBuf> {
    let mut folders = vec![std::env::temp_dir().join("borrowed-compute").join("job")];
    folders.extend(std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("x")));
    folders.extend(toolchain_dirs());
    folders
}

fn firewall_rule_exists() -> bool {
    std::process::Command::new("netsh")
        .args(["advfirewall", "firewall", "show", "rule", &format!("name={FIREWALL_RULE}")])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Runs [`setup`] elevated: asks Windows to start this program as an administrator with
/// [`SETUP_ARG`], which shows the UAC prompt, and waits for it. Declining is an error.
pub fn request_setup() -> io::Result<()> {
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    let program = wide(std::env::current_exe()?.as_os_str());
    let verb = wide(OsStr::new("runas"));
    let args = wide(OsStr::new(SETUP_ARG));
    // SAFETY: plain data; every string outlives the call.
    let mut info: SHELLEXECUTEINFOW = unsafe { zeroed() };
    info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS;
    info.lpVerb = verb.as_ptr();
    info.lpFile = program.as_ptr();
    info.lpParameters = args.as_ptr();
    check(unsafe { ShellExecuteExW(&mut info) })?;
    if info.hProcess.is_null() {
        return Err(io::Error::other("setup did not start"));
    }
    // SAFETY: the process handle ShellExecuteExW returned, now ours.
    let process = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
    match wait(&process)? {
        0 => Ok(()),
        code => Err(io::Error::other(format!("setup ended with code {code}"))),
    }
}

/// Handles the agent program's helper modes: a relay ([`RELAY_ARG`] port) inside a job's
/// AppContainer, or the elevated setup. `None` for a normal start.
pub fn helper_main() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).take(2).collect();
    match args.first().map(String::as_str) {
        Some(RELAY_ARG) => Some(args.get(1).and_then(|p| p.parse().ok()).map_or(2, relay_main)),
        Some(LAUNCH_ARG) => Some(launcher_main()),
        Some(SETUP_ARG) => Some(match setup() {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("{e}");
                1
            }
        }),
        Some(SETUP_CHECK_ARG) => Some(setup_needed() as i32),
        _ => None,
    }
}

fn well_known_sid(kind: WELL_KNOWN_SID_TYPE) -> io::Result<[u8; SECURITY_MAX_SID_SIZE as usize]> {
    let mut buffer = [0u8; SECURITY_MAX_SID_SIZE as usize];
    let mut size = buffer.len() as u32;
    // SAFETY: the buffer is SECURITY_MAX_SID_SIZE bytes, as `size` says.
    check(unsafe { CreateWellKnownSid(kind, null_mut(), buffer.as_mut_ptr() as PSID, &mut size) })?;
    Ok(buffer)
}

fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let (mut read, mut write) = (null_mut(), null_mut());
    // SAFETY: output pointers to locals; both handles are ours on success.
    check(unsafe { CreatePipe(&mut read, &mut write, null(), 0) })?;
    Ok(unsafe { (OwnedHandle::from_raw_handle(read), OwnedHandle::from_raw_handle(write)) })
}

/// A process-thread attribute list, deleted when dropped.
struct AttributeList(Vec<usize>);

impl AttributeList {
    fn new(count: u32) -> io::Result<Self> {
        let mut size = 0;
        // SAFETY: a size query; it fails by design and fills in `size`.
        unsafe { InitializeProcThreadAttributeList(null_mut(), count, 0, &mut size) };
        let mut buffer = vec![0usize; size.div_ceil(size_of::<usize>())];
        // SAFETY: a buffer of at least `size` bytes, aligned for pointers.
        check(unsafe { InitializeProcThreadAttributeList(buffer.as_mut_ptr() as _, count, 0, &mut size) })?;
        Ok(AttributeList(buffer))
    }

    fn ptr(&self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_ptr() as _
    }

    /// The value must outlive the process creation that uses this list.
    fn set(&self, attribute: u32, value: *const core::ffi::c_void, size: usize) -> io::Result<()> {
        // SAFETY: an initialized list; the caller keeps `value` alive.
        check(unsafe { UpdateProcThreadAttribute(self.ptr(), 0, attribute as usize, value, size, null_mut(), null()) })
    }
}

impl Drop for AttributeList {
    fn drop(&mut self) {
        // SAFETY: an initialized list.
        unsafe { DeleteProcThreadAttributeList(self.ptr()) };
    }
}

/// The application and command line for CreateProcessW. Batch files (`npm.cmd`) only run
/// through cmd.exe. Its metacharacters in arguments are not escaped: the job runs code of
/// its sender's choosing anyway, confined the same either way.
///
/// Inside the AppContainer cmd.exe runs a batch file by a path relative to the job's folder,
/// or by name from a folder on PATH that jobs may read; a full path is refused. So a
/// batch file in the job's folder is named relative to it; batch files that only start a
/// Node script (`npm.cmd`, `yarn.cmd`, `pnpm.cmd`) run that script with Node directly
/// ([`node_shim`]); any other batch file outside the job's folder is named by its name
/// alone when on PATH, which works only outside the AppContainer.
fn command_line(program: &Path, args: &[String], cwd: &Path, path: Option<&OsStr>) -> (Vec<u16>, Vec<u16>) {
    let is_batch = program
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
    if let (true, Err(_), Some((node, script))) = (is_batch, program.strip_prefix(cwd), node_shim(program, path)) {
        let mut line = Vec::new();
        quote(node.as_os_str(), &mut line);
        line.push(' ' as u16);
        quote(script.as_os_str(), &mut line);
        for arg in args {
            line.push(' ' as u16);
            quote(OsStr::new(arg), &mut line);
        }
        line.push(0);
        return (wide(node.as_os_str()), line);
    }
    let mut line = Vec::new();
    if is_batch {
        let cmd = std::env::var_os("ComSpec").unwrap_or_else(|| "C:\\Windows\\System32\\cmd.exe".into());
        line.extend("cmd.exe /d /s /c \"".encode_utf16());
        let on_path = |dir: &Path| path.is_some_and(|p| std::env::split_paths(p).any(|d| d == dir));
        let named = match (program.strip_prefix(cwd), program.parent(), program.file_name()) {
            (Ok(relative), _, _) => Path::new(".").join(relative),
            (_, Some(dir), Some(name)) if on_path(dir) => PathBuf::from(name),
            _ => program.to_path_buf(),
        };
        quote(named.as_os_str(), &mut line);
        for arg in args {
            line.push(' ' as u16);
            quote(OsStr::new(arg), &mut line);
        }
        line.push('"' as u16);
        line.push(0);
        return (wide(&cmd), line);
    }
    quote(program.as_os_str(), &mut line);
    // cmd.exe reads a script as it stands, between the first quote and the last, and does
    // not know `\"`, which every other program does.
    if let (true, Some((script, before))) = (program.file_stem().is_some_and(|n| n.eq_ignore_ascii_case("cmd")), args.split_last()) {
        if before.last().is_some_and(|a| a.eq_ignore_ascii_case("/c")) {
            line.extend(format!(" /s {} \"{script}\"\0", before.join(" ")).encode_utf16());
            return (wide(program.as_os_str()), line);
        }
    }
    for arg in args {
        line.push(' ' as u16);
        quote(OsStr::new(arg), &mut line);
    }
    line.push(0);
    (wide(program.as_os_str()), line)
}

/// The job's `NODE_OPTIONS`, plus the switches Node needs inside the AppContainer when
/// `paths_resolve` is false. Node's module loader resolves every file it loads through
/// each folder above it, starting with `C:\`, whose attributes an AppContainer may not
/// read until [`setup`] has run ("EPERM: operation not permitted, lstat 'C:\'"), so no
/// script would load. Keeping paths as given skips that walk; the cost is that a
/// symlinked package (pnpm's layout) loads by its link path and misses its dependencies.
/// `preload` is loaded before the program ([`crate::job_node`]).
fn node_options(env: &[(OsString, OsString)], paths_resolve: bool, preload: Option<&Path>) -> OsString {
    let own = env
        .iter()
        .rev()
        .find(|(k, _)| k.eq_ignore_ascii_case("NODE_OPTIONS"))
        .map(|(_, v)| v.clone())
        .or_else(|| std::env::var_os("NODE_OPTIONS"))
        .unwrap_or_default();
    let mut options = Vec::new();
    if !paths_resolve {
        options.push(OsString::from("--preserve-symlinks --preserve-symlinks-main"));
    }
    if let Some(file) = preload {
        // Node reads a backslash inside the quotes as an escape.
        options.push(format!("--require \"{}\"", file.display().to_string().replace('\\', "/")).into());
    }
    if !own.is_empty() {
        options.push(own);
    }
    options.join(OsStr::new(" "))
}

/// For a batch file that only starts a Node script: `node.exe` and the script. That is
/// Node's own `npm.cmd` and `npx.cmd`, and every shim npm writes for a global package
/// (`yarn.cmd`, `pnpm.cmd` in `%APPDATA%\npm`) or Corepack's in Node's folder. Node is
/// the first on `path`, which is the one made for jobs ([`crate::job_node`]), else the one
/// beside the batch file.
fn node_shim(program: &Path, path: Option<&OsStr>) -> Option<(PathBuf, PathBuf)> {
    let dir = program.parent()?;
    let script = node_script(program)?;
    let node = path.into_iter().flat_map(std::env::split_paths).chain([dir.to_path_buf()]).map(|d| d.join("node.exe")).find(|n| n.is_file())?;
    Some((node, script))
}

/// The batch files in Node's own folder that only start a script with it, and the scripts.
pub(crate) fn node_commands(dir: &Path) -> Vec<(OsString, PathBuf)> {
    let files = std::fs::read_dir(dir).into_iter().flatten().filter_map(|e| Some(e.ok()?.path()));
    files.filter(|f| f.extension().is_some_and(|e| e.eq_ignore_ascii_case("cmd")))
        .filter_map(|f| Some((f.file_name()?.to_os_string(), node_script(&f)?)))
        .collect()
}

/// The script a batch file only starts with Node, if that is all it does.
fn node_script(program: &Path) -> Option<PathBuf> {
    let dir = program.parent()?;
    let name = program.file_stem()?.to_str()?.to_ascii_lowercase();
    let script = if name == "npm" || name == "npx" {
        dir.join("node_modules").join("npm").join("bin").join(format!("{name}-cli.js"))
    } else {
        let text = std::fs::read(program).ok().filter(|t| t.len() < 64 << 10)?;
        dir.join(shim_script(&String::from_utf8_lossy(&text))?)
    };
    script.is_file().then_some(script)
}

/// The script a cmd-shim batch file runs, relative to its folder. Its last line ends in
/// `"%_prog%"  "%dp0%\node_modules\yarn\bin\yarn.js" %*`.
fn shim_script(text: &str) -> Option<String> {
    text.lines().rev().find_map(|line| {
        let start = line.find("\"%dp0%\\").or_else(|| line.find("\"%~dp0\\"))?;
        let rest = &line[start + 1..];
        let end = rest.find('"')?;
        let (relative, after) = (rest[..end].split_once('\\')?.1, &rest[end + 1..]);
        let script = [".js", ".cjs", ".mjs"].iter().any(|e| relative.to_ascii_lowercase().ends_with(e));
        (script && after.trim_start().starts_with("%*")).then(|| relative.to_string())
    })
}

/// Quotes one argument the way the C runtime splits command lines.
fn quote(arg: &OsStr, out: &mut Vec<u16>) {
    let arg: Vec<u16> = arg.encode_wide().collect();
    let plain = !arg.is_empty() && !arg.iter().any(|&c| c == ' ' as u16 || c == '\t' as u16 || c == '"' as u16);
    if plain {
        out.extend(arg);
        return;
    }
    out.push('"' as u16);
    let mut backslashes = 0;
    for c in arg {
        if c == '\\' as u16 {
            backslashes += 1;
        } else {
            if c == '"' as u16 {
                // Double the backslashes before a quote, then escape the quote.
                out.extend(std::iter::repeat_n('\\' as u16, backslashes + 1));
            }
            backslashes = 0;
        }
        out.push(c);
    }
    // Backslashes before the closing quote are doubled too.
    out.extend(std::iter::repeat_n('\\' as u16, backslashes));
    out.push('"' as u16);
}

/// The agent's environment with `overrides` applied, as a sorted, double-NUL-terminated
/// block. Windows names are case-insensitive.
fn environment_block(overrides: &[(OsString, OsString)]) -> Vec<u16> {
    let mut vars: std::collections::BTreeMap<String, (OsString, OsString)> = std::collections::BTreeMap::new();
    for (k, v) in std::env::vars_os().chain(overrides.iter().cloned()) {
        vars.insert(k.to_string_lossy().to_uppercase(), (k, v));
    }
    let mut block = Vec::new();
    for (k, v) in vars.into_values() {
        block.extend(k.encode_wide());
        block.push('=' as u16);
        block.extend(v.encode_wide());
        block.push(0);
    }
    block.push(0);
    block
}

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}

fn check(ok: BOOL) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// The script a Node shim runs, for the runner's tests.
#[cfg(test)]
pub(crate) fn shim_script_for_tests(program: &Path) -> Option<PathBuf> {
    node_shim(program, std::env::var_os("PATH").as_deref()).map(|(_, script)| script)
}

/// [`command_line`] as strings, for the runner's tests.
#[cfg(test)]
pub(crate) fn command_line_for_tests(program: &Path, args: &[String], cwd: &Path) -> (String, String) {
    let (application, line) = command_line(program, args, cwd, None);
    let text = |w: &[u16]| String::from_utf16_lossy(w).trim_end_matches('\0').to_string();
    (text(&application), text(&line))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_is_told_of_its_own_drives() {
        let wide = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        let drives = JobDrives(vec![JobDrive { letter: "W:".into(), target: String::new(), folders: vec![wide(r"C:\Users\someone\Temp\job-ab"), wide(r"C:\Users\SOMEON~1\Temp\job-ab")] }]);
        let seen = |s: &str| String::from_utf16(&drives.seen(&wide(s))).unwrap();
        assert_eq!(seen(r#""c:\users\someone\temp\job-ab\project\a.exe" -x C:\Users\SOMEON~1\Temp\job-ab"#), r#""W:\project\a.exe" -x W:\"#);
        assert_eq!(seen("--require \"C:/Users/someone/Temp/job-ab/job.cjs\""), "--require \"W:/job.cjs\"");
        assert_eq!(seen(r"C:\Users\someone\Temp\job-abc\x;D:\é"), r"C:\Users\someone\Temp\job-abc\x;D:\é", "another folder that starts the same");
    }

    /// Not a test: what [`Launcher`] starts when the unit tests run a job.
    #[test]
    fn launcher() {
        if std::env::var_os(LAUNCH_ORDER).is_some() {
            std::process::exit(launcher_main());
        }
    }

    fn quoted(arg: &str) -> String {
        let mut out = Vec::new();
        quote(OsStr::new(arg), &mut out);
        String::from_utf16(&out).unwrap()
    }

    #[test]
    fn quotes_like_the_c_runtime() {
        assert_eq!(quoted("plain"), "plain");
        assert_eq!(quoted(""), "\"\"");
        assert_eq!(quoted("two words"), "\"two words\"");
        assert_eq!(quoted("say \"hi\""), "\"say \\\"hi\\\"\"");
        assert_eq!(quoted("C:\\dir with space\\"), "\"C:\\dir with space\\\\\"");
        assert_eq!(quoted("a\\\\\"b"), "\"a\\\\\\\\\\\"b\"");
    }

    #[test]
    fn batch_files_run_through_cmd() {
        let (app, line) = command_line(Path::new("C:\\nodejs\\npm.cmd"), &["run".into(), "build it".into()], Path::new("C:\\work"), None);
        let app = String::from_utf16_lossy(&app);
        assert!(app.to_lowercase().ends_with("cmd.exe\0"), "{app}");
        assert_eq!(String::from_utf16_lossy(&line), "cmd.exe /d /s /c \"C:\\nodejs\\npm.cmd run \"build it\"\"\0");
        let (_, line) = command_line(Path::new("C:\\work\\scripts\\go.cmd"), &[], Path::new("C:\\work"), None);
        assert_eq!(String::from_utf16_lossy(&line), "cmd.exe /d /s /c \".\\scripts\\go.cmd\"\0");
        let path = OsString::from("C:\\Windows;C:\\nodejs");
        let (_, line) = command_line(Path::new("C:\\nodejs\\npm.cmd"), &["test".into()], Path::new("C:\\work"), Some(&path));
        assert_eq!(String::from_utf16_lossy(&line), "cmd.exe /d /s /c \"npm.cmd test\"\0");
    }

    #[test]
    fn node_keeps_the_job_s_own_options() {
        let own = [("node_options".into(), "--max-old-space-size=4096".into())];
        assert_eq!(node_options(&own, false, None), "--preserve-symlinks --preserve-symlinks-main --max-old-space-size=4096");
        assert_eq!(node_options(&own, true, None), "--max-old-space-size=4096");
        let script = Path::new(r"C:\A b\job.cjs");
        assert_eq!(node_options(&own, true, Some(script)), "--require \"C:/A b/job.cjs\" --max-old-space-size=4096");
    }

    #[test]
    fn finds_the_script_a_shim_runs() {
        let yarn = "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\r\n\
            IF EXIST \"%dp0%\\node.exe\" (\r\n  SET \"_prog=%dp0%\\node.exe\"\r\n) ELSE (\r\n  SET \"_prog=node\"\r\n)\r\n\r\n\
            endLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & \"%_prog%\"  \"%dp0%\\node_modules\\yarn\\bin\\yarn.js\" %*\r\n";
        assert_eq!(shim_script(yarn).as_deref(), Some("node_modules\\yarn\\bin\\yarn.js"));
        assert_eq!(shim_script("@echo off\r\n\"%dp0%\\tool.exe\" %*\r\n"), None);
    }

    #[test]
    fn environment_overrides_are_case_insensitive() {
        let block = environment_block(&[("path".into(), "X".into())]);
        let text = String::from_utf16_lossy(&block);
        let paths: Vec<_> = text.split('\0').filter(|v| v.to_uppercase().starts_with("PATH=")).collect();
        assert_eq!(paths, ["path=X"]);
        assert!(text.ends_with("\0\0"));
    }
}
