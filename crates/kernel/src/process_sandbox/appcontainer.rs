//! Windows process sandbox: an AppContainer per agent sandbox and a Job
//! Object per command.
//!
//! Linux analogue: the user, mount, IPC and network namespaces (the
//! AppContainer token: its own SID and no capability SIDs, so no network,
//! no named object of the session, and no file it was not granted) plus a
//! cgroup (the job: process count, memory, CPU rate, UI restrictions, and
//! the whole process tree killed at once, also when the kernel dies).

use std::ffi::{c_void, OsStr, OsString};
use std::io::Read;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, SetHandleInformation, ERROR_ACCESS_DENIED, ERROR_SUCCESS,
    HANDLE, HANDLE_FLAG_INHERIT, HLOCAL, STILL_ACTIVE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertSidToStringSidW,
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW, SetEntriesInAclW,
    SetNamedSecurityInfoW, ACCESS_MODE, EXPLICIT_ACCESS_W, GRANT_ACCESS, NO_MULTIPLE_TRUSTEE,
    REVOKE_ACCESS, SDDL_REVISION_1, SE_FILE_OBJECT, TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
};
use windows_sys::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeleteAppContainerProfile, GetAppContainerFolderPath,
};
use windows_sys::Win32::Security::{
    AclSizeInformation, AddAccessAllowedAceEx, AddAce, CopySid, EqualSid, FreeSid, GetAce,
    GetAclInformation, GetLengthSid, GetSecurityDescriptorControl, GetSecurityDescriptorDacl,
    GetSecurityDescriptorSacl, InitializeAcl, ACE_HEADER, ACL, ACL_REVISION, ACL_SIZE_INFORMATION,
    DACL_SECURITY_INFORMATION, INHERITED_ACE, INHERIT_ONLY, LABEL_SECURITY_INFORMATION,
    NO_INHERITANCE, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SECURITY_CAPABILITIES, SE_DACL_PROTECTED, SUB_CONTAINERS_AND_OBJECTS_INHERIT,
    UNPROTECTED_DACL_SECURITY_INFORMATION,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_DELETE_CHILD, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicAccountingInformation,
    JobObjectBasicUIRestrictions, JobObjectCpuRateControlInformation,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    TerminateJobObject, JOBOBJECTINFOCLASS, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JOBOBJECT_BASIC_UI_RESTRICTIONS, JOBOBJECT_CPU_RATE_CONTROL_INFORMATION,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_CPU_RATE_CONTROL_ENABLE,
    JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
    JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_JOB_MEMORY,
    JOB_OBJECT_LIMIT_JOB_TIME, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
    JOB_OBJECT_UILIMIT_DESKTOP, JOB_OBJECT_UILIMIT_DISPLAYSETTINGS, JOB_OBJECT_UILIMIT_EXITWINDOWS,
    JOB_OBJECT_UILIMIT_GLOBALATOMS, JOB_OBJECT_UILIMIT_HANDLES, JOB_OBJECT_UILIMIT_READCLIPBOARD,
    JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS, JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    RRF_RT_REG_SZ,
};
use windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
    InitializeProcThreadAttributeList, OpenProcess, ResumeThread, TerminateProcess,
    UpdateProcThreadAttribute, WaitForSingleObject, CREATE_NO_WINDOW, CREATE_SUSPENDED,
    CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, INFINITE, PROCESS_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, STARTF_USESTDHANDLES, STARTUPINFOEXW,
};

use super::{ProcessLimits, ProcessSandboxSettings};

/// Every Starlings AppContainer profile is named `starlings.<pid>.<random>`,
/// where `<pid>` is the kernel process that created it.
pub const PROFILE_PREFIX: &str = "starlings.";
/// Where Windows records AppContainer profiles of the current user.
const MAPPINGS_KEY: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppContainer\Mappings";
/// How long killing a job's processes may take.
const STOP_DEADLINE: Duration = Duration::from_secs(15);
/// The workspace directory itself: usable, but its entries cannot be
/// deleted or renamed through it (no `FILE_DELETE_CHILD`), and its owner
/// and access list cannot change.
const ROOT_RIGHTS: u32 = FILE_GENERIC_READ | FILE_GENERIC_WRITE | FILE_GENERIC_EXECUTE;
/// Everything below the workspace directory.
const TREE_RIGHTS: u32 = ROOT_RIGHTS | DELETE | FILE_DELETE_CHILD;
/// AppContainer processes run at low integrity, and mandatory integrity
/// control forbids writing up to the default medium label: the workspace
/// tree is labelled low while the container exists.
const LOW_LABEL: &str = "S:(ML;OICI;NW;;;LW)";
/// The default label, restored when the container is deleted.
const MEDIUM_LABEL: &str = "S:(ML;OICI;NW;;;ME)";
/// What the container may do with a protected workspace entry and
/// everything in it.
const READ_RIGHTS: u32 = FILE_GENERIC_READ | FILE_GENERIC_EXECUTE;

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

fn os_error(what: &str) -> String {
    format!("{what}: {}", std::io::Error::last_os_error())
}

/// A copy of a NUL-terminated string the system allocated.
///
/// # Safety
/// `text` must be a valid NUL-terminated string.
unsafe fn copy_wide(text: *const u16) -> OsString {
    let length = (0..).take_while(|&index| *text.add(index) != 0).count();
    OsString::from_wide(std::slice::from_raw_parts(text, length))
}

/// `path` without a `\\?\` prefix when it is a plain drive path: the
/// process working directory cannot be a verbatim path.
fn plain(path: &Path) -> PathBuf {
    match path.to_str().and_then(|text| text.strip_prefix(r"\\?\")) {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path.to_path_buf(),
    }
}

fn system_root() -> PathBuf {
    let mut buffer = [0u16; 260];
    // SAFETY: the buffer holds `buffer.len()` characters.
    let length = unsafe { GetSystemWindowsDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
    match usize::try_from(length) {
        Ok(length) if length > 0 && length < buffer.len() => {
            PathBuf::from(OsString::from_wide(&buffer[..length]))
        }
        _ => PathBuf::from(r"C:\Windows"),
    }
}

/// Directories searched for a bare program name, and the command's `PATH`.
fn search_path() -> Vec<PathBuf> {
    let root = system_root();
    vec![
        root.join("System32"),
        root.clone(),
        root.join(r"System32\Wbem"),
        root.join(r"System32\WindowsPowerShell\v1.0"),
    ]
}

/// One agent sandbox's AppContainer: a profile with a unique SID that has
/// no capabilities, granted the workspace and nothing else.
#[derive(Debug)]
pub struct AppContainer {
    name: String,
    /// The container SID, copied into 4-byte aligned storage.
    sid: Box<[u32]>,
    workspace: PathBuf,
    /// Protected entries this container may only read, with their original
    /// access lists (SDDL), restored when the container is deleted.
    protected: Mutex<Vec<(PathBuf, String)>>,
    /// Host paths outside the workspace granted read access (a service's
    /// program and read-only paths), revoked when the container is deleted.
    granted: Mutex<Vec<PathBuf>>,
}

impl AppContainer {
    /// Create the profile and grant it `workspace`: full use of everything
    /// below it, and of the directory itself except deleting or renaming
    /// its entries through it and changing its owner or access list.
    pub fn create(workspace: &Path) -> Result<Self, String> {
        let workspace = std::fs::canonicalize(workspace)
            .map_err(|error| format!("sandbox workspace unavailable: {error}"))?;
        let name = format!(
            "{PROFILE_PREFIX}{}.{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        );
        let wide_name = wide(&name);
        let mut sid: PSID = null_mut();
        // SAFETY: valid NUL-terminated strings; no capabilities; `sid`
        // receives a SID released with FreeSid.
        let result = unsafe {
            CreateAppContainerProfile(
                wide_name.as_ptr(),
                wide_name.as_ptr(),
                wide_name.as_ptr(),
                null(),
                0,
                &mut sid,
            )
        };
        if result < 0 {
            return Err(format!(
                "process sandbox unavailable: the AppContainer profile could not be created (HRESULT {result:#010x})"
            ));
        }
        // SAFETY: `sid` is a valid SID from CreateAppContainerProfile; the
        // copy fits the buffer sized from its length.
        let sid = unsafe {
            let length = GetLengthSid(sid);
            let mut copy = vec![0u32; (length as usize).div_ceil(4)].into_boxed_slice();
            let copied = CopySid(length, copy.as_mut_ptr().cast(), sid);
            FreeSid(sid);
            if copied == 0 {
                return Err(os_error("the AppContainer SID could not be copied"));
            }
            copy
        };
        let container = Self {
            name,
            sid,
            workspace,
            protected: Mutex::new(Vec::new()),
            granted: Mutex::new(Vec::new()),
        };
        container.update_access(
            &container.workspace,
            &[
                container.entry(GRANT_ACCESS, ROOT_RIGHTS, NO_INHERITANCE),
                container.entry(
                    GRANT_ACCESS,
                    TREE_RIGHTS,
                    INHERIT_ONLY | SUB_CONTAINERS_AND_OBJECTS_INHERIT,
                ),
            ],
        )?;
        set_label(&container.workspace, LOW_LABEL)?;
        Ok(container)
    }

    fn sid(&self) -> PSID {
        self.sid.as_ptr() as PSID
    }

    fn entry(&self, mode: ACCESS_MODE, rights: u32, inheritance: u32) -> EXPLICIT_ACCESS_W {
        EXPLICIT_ACCESS_W {
            grfAccessPermissions: rights,
            grfAccessMode: mode,
            grfInheritance: inheritance,
            Trustee: TRUSTEE_W {
                pMultipleTrustee: null_mut(),
                MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_UNKNOWN,
                ptstrName: self.sid() as *mut u16,
            },
        }
    }

    /// Merge `entries` into the access list of `path`; inheritable entries
    /// reach everything below it.
    fn update_access(&self, path: &Path, entries: &[EXPLICIT_ACCESS_W]) -> Result<(), String> {
        let name = wide(path);
        let failed = |what: &str, status: u32| {
            format!(
                "sandbox access to {} could not be {what}: {}",
                path.display(),
                std::io::Error::from_raw_os_error(status as i32)
            )
        };
        // SAFETY: `name` is NUL-terminated; the returned descriptor (which
        // owns `current`) and the new list are released with LocalFree.
        unsafe {
            let mut current: *mut ACL = null_mut();
            let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
            let status = GetNamedSecurityInfoW(
                name.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                &mut current,
                null_mut(),
                &mut descriptor,
            );
            if status != ERROR_SUCCESS {
                return Err(failed("read", status));
            }
            let mut updated: *mut ACL = null_mut();
            let status = SetEntriesInAclW(
                entries.len() as u32,
                entries.as_ptr(),
                current,
                &mut updated,
            );
            LocalFree(descriptor as HLOCAL);
            if status != ERROR_SUCCESS {
                return Err(failed("prepared", status));
            }
            let status = SetNamedSecurityInfoW(
                name.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                updated,
                null(),
            );
            LocalFree(updated as HLOCAL);
            if status != ERROR_SUCCESS {
                return Err(failed("changed", status));
            }
        }
        Ok(())
    }

    /// Let the container read and execute `path` (and, for a directory,
    /// everything below it). Paths every AppContainer can already read (the
    /// system and program directories) are left alone.
    fn grant_read(&self, path: &Path) -> Result<(), String> {
        let path = plain(
            &std::fs::canonicalize(path)
                .map_err(|error| format!("{} is not usable: {error}", path.display()))?,
        );
        if default_readable_roots().any(|root| path.starts_with(root)) {
            return Ok(());
        }
        let inheritance = if path.is_dir() {
            SUB_CONTAINERS_AND_OBJECTS_INHERIT
        } else {
            NO_INHERITANCE
        };
        self.update_access(&path, &[self.entry(GRANT_ACCESS, READ_RIGHTS, inheritance)])?;
        if let Ok(mut granted) = self.granted.lock() {
            granted.push(path);
        }
        Ok(())
    }

    /// Make protected workspace entries that exist now read-only for the
    /// container. Runs before each command, while none of the container's
    /// processes is running.
    fn protect(&self) -> Result<(), String> {
        let mut done = self
            .protected
            .lock()
            .map_err(|_| "sandbox protection state unavailable".to_string())?;
        for entry in super::protected_entries(&self.workspace) {
            if done.iter().any(|(path, _)| *path == entry) {
                continue;
            }
            let original = self.restrict(&entry)?;
            done.push((entry, original));
        }
        Ok(())
    }

    /// Give `path` a protected access list: every entry it has now, made
    /// explicit, except this container's, plus read access for it. An
    /// AppContainer is granted only what an allow entry grants it (deny
    /// entries for its SID are not applied), so the inherited workspace
    /// grant has to go. Returns the original list for [`restore`].
    fn restrict(&self, path: &Path) -> Result<String, String> {
        let name = wide(path);
        let failed = |what: &str| {
            format!(
                "protected entry {} could not be {what}: {}",
                path.display(),
                std::io::Error::last_os_error()
            )
        };
        let inheritance = if path.is_dir() {
            SUB_CONTAINERS_AND_OBJECTS_INHERIT
        } else {
            NO_INHERITANCE
        };
        // SAFETY: `name` is NUL-terminated; the descriptor (which owns
        // `current`) and the SDDL text are released with LocalFree; the new
        // list lives in `buffer`, sized for every copied entry plus one.
        unsafe {
            let mut current: *mut ACL = null_mut();
            let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
            if GetNamedSecurityInfoW(
                name.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                &mut current,
                null_mut(),
                &mut descriptor,
            ) != ERROR_SUCCESS
            {
                return Err(failed("read"));
            }
            let result = (|| {
                let mut text = null_mut();
                if ConvertSecurityDescriptorToStringSecurityDescriptorW(
                    descriptor,
                    SDDL_REVISION_1,
                    DACL_SECURITY_INFORMATION,
                    &mut text,
                    null_mut(),
                ) == 0
                {
                    return Err(failed("recorded"));
                }
                let original = copy_wide(text).to_string_lossy().into_owned();
                LocalFree(text as HLOCAL);
                let mut size = ACL_SIZE_INFORMATION::default();
                if current.is_null()
                    || GetAclInformation(
                        current,
                        (&mut size as *mut ACL_SIZE_INFORMATION).cast(),
                        std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
                        AclSizeInformation,
                    ) == 0
                {
                    return Err(failed("read"));
                }
                let bytes = size.AclBytesInUse as usize + 16 + GetLengthSid(self.sid()) as usize;
                let mut buffer = vec![0u32; bytes.div_ceil(4)];
                let list = buffer.as_mut_ptr() as *mut ACL;
                if InitializeAcl(list, (buffer.len() * 4) as u32, ACL_REVISION) == 0 {
                    return Err(failed("prepared"));
                }
                for index in 0..size.AceCount {
                    let mut ace: *mut c_void = null_mut();
                    if GetAce(current, index, &mut ace) == 0 {
                        return Err(failed("read"));
                    }
                    let header = &mut *(ace as *mut ACE_HEADER);
                    // Allow and deny entries hold their SID after the mask.
                    let ours = header.AceType <= 1
                        && EqualSid((ace as *mut u8).add(8) as PSID, self.sid()) != 0;
                    if ours {
                        continue;
                    }
                    header.AceFlags &= !(INHERITED_ACE as u8);
                    if AddAce(list, ACL_REVISION, u32::MAX, ace, u32::from(header.AceSize)) == 0 {
                        return Err(failed("prepared"));
                    }
                }
                if AddAccessAllowedAceEx(list, ACL_REVISION, inheritance, READ_RIGHTS, self.sid())
                    == 0
                {
                    return Err(failed("prepared"));
                }
                let status = SetNamedSecurityInfoW(
                    name.as_ptr(),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                    null_mut(),
                    null_mut(),
                    list,
                    null(),
                );
                if status != ERROR_SUCCESS {
                    return Err(format!(
                        "protected entry {} could not be changed: {}",
                        path.display(),
                        std::io::Error::from_raw_os_error(status as i32)
                    ));
                }
                Ok(original)
            })();
            LocalFree(descriptor as HLOCAL);
            result
        }
    }

    /// The profile's private folder (`...\Packages\<name>\AC`).
    fn folder(&self) -> Option<PathBuf> {
        // SAFETY: valid SID in; each returned string is copied, then
        // released the way its documentation requires.
        unsafe {
            let mut text = null_mut();
            if ConvertSidToStringSidW(self.sid(), &mut text) == 0 {
                return None;
            }
            let sid = wide(copy_wide(text));
            LocalFree(text as HLOCAL);
            let mut folder = null_mut();
            if GetAppContainerFolderPath(sid.as_ptr(), &mut folder) < 0 {
                return None;
            }
            let path = PathBuf::from(copy_wide(folder));
            CoTaskMemFree(folder as *const c_void);
            Some(path)
        }
    }
}

/// Put back the access list `restrict` recorded for `path`.
fn restore(path: &Path, original: &str) -> Result<(), String> {
    let name = wide(path);
    let text = wide(original);
    // SAFETY: NUL-terminated strings; the descriptor (which owns `list`) is
    // released with LocalFree.
    unsafe {
        let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        ) == 0
        {
            return Err(os_error(&format!(
                "{} could not be restored",
                path.display()
            )));
        }
        let (mut present, mut defaulted, mut list) = (0, 0, null_mut());
        let (mut control, mut revision) = (0u16, 0u32);
        GetSecurityDescriptorDacl(descriptor, &mut present, &mut list, &mut defaulted);
        GetSecurityDescriptorControl(descriptor, &mut control, &mut revision);
        let protection = if control & SE_DACL_PROTECTED != 0 {
            PROTECTED_DACL_SECURITY_INFORMATION
        } else {
            UNPROTECTED_DACL_SECURITY_INFORMATION
        };
        let status = SetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | protection,
            null_mut(),
            null_mut(),
            list,
            null(),
        );
        LocalFree(descriptor as HLOCAL);
        if status != ERROR_SUCCESS {
            return Err(format!(
                "{} could not be restored: {}",
                path.display(),
                std::io::Error::from_raw_os_error(status as i32)
            ));
        }
    }
    Ok(())
}

impl Drop for AppContainer {
    fn drop(&mut self) {
        // Protected entries first, so they inherit the workspace's list again
        // before the container's grant is taken off the whole tree.
        if let Ok(protected) = self.protected.lock() {
            for (path, original) in protected.iter().filter(|(path, _)| path.exists()) {
                if let Err(error) = restore(path, original) {
                    tracing::warn!("{error}");
                }
            }
        }
        let revoke = [self.entry(REVOKE_ACCESS, 0, NO_INHERITANCE)];
        if let Ok(granted) = self.granted.lock() {
            for path in granted.iter().filter(|path| path.exists()) {
                if let Err(error) = self.update_access(path, &revoke) {
                    tracing::warn!("{error}");
                }
            }
        }
        if self.workspace.exists() {
            let restored = self
                .update_access(&self.workspace, &revoke)
                .and_then(|()| set_label(&self.workspace, MEDIUM_LABEL));
            if let Err(error) = restored {
                tracing::warn!("{error}");
            }
        }
        let name = wide(&self.name);
        // SAFETY: NUL-terminated profile name.
        let result = unsafe { DeleteAppContainerProfile(name.as_ptr()) };
        if result < 0 {
            tracing::warn!(
                profile = %self.name,
                "the AppContainer profile could not be deleted (HRESULT {result:#010x})"
            );
        }
    }
}

/// Replace the integrity label of `path` with the one in `sddl`; an
/// inheritable label reaches everything below it.
fn set_label(path: &Path, sddl: &str) -> Result<(), String> {
    let name = wide(path);
    let text = wide(sddl);
    let failed = || format!("the integrity label of {} could not be set", path.display());
    // SAFETY: NUL-terminated strings; the descriptor (which owns `label`)
    // is released with LocalFree.
    unsafe {
        let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        ) == 0
        {
            return Err(os_error(&failed()));
        }
        let (mut present, mut defaulted) = (0, 0);
        let mut label: *mut ACL = null_mut();
        let status =
            if GetSecurityDescriptorSacl(descriptor, &mut present, &mut label, &mut defaulted) == 0
            {
                u32::MAX
            } else {
                SetNamedSecurityInfoW(
                    name.as_ptr(),
                    SE_FILE_OBJECT,
                    LABEL_SECURITY_INFORMATION,
                    null_mut(),
                    null_mut(),
                    null(),
                    label,
                )
            };
        LocalFree(descriptor as HLOCAL);
        if status != ERROR_SUCCESS {
            return Err(format!(
                "{}: {}",
                failed(),
                std::io::Error::from_raw_os_error(status as i32)
            ));
        }
    }
    Ok(())
}

/// One command's job: limits, UI restrictions, and the kill switch for
/// every process in it. Dropping it kills them and waits until none is left.
struct Job(OwnedHandle);

impl Job {
    fn create(limits: &ProcessLimits) -> Result<Self, String> {
        Self::new(limits, true)
    }

    /// A job for `limits`; `cpu_time` adds the CPU-time backstop behind the
    /// wall-clock timeout (not for a long-lived service).
    fn new(limits: &ProcessLimits, cpu_time: bool) -> Result<Self, String> {
        // SAFETY: anonymous job with default security.
        let handle = unsafe { CreateJobObjectW(null(), null()) };
        if handle.is_null() {
            return Err(os_error("the sandbox job could not be created"));
        }
        // SAFETY: a fresh handle owned by nothing else.
        let job = Job(unsafe { OwnedHandle::from_raw_handle(handle as RawHandle) });
        let memory = usize::try_from(limits.memory_bytes).unwrap_or(usize::MAX);
        let mut extended = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        // No JOB_OBJECT_LIMIT_BREAKAWAY_OK: nothing can leave the job.
        extended.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | JOB_OBJECT_LIMIT_PROCESS_MEMORY
            | JOB_OBJECT_LIMIT_JOB_MEMORY
            | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
        if cpu_time {
            extended.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_JOB_TIME;
        }
        extended.BasicLimitInformation.ActiveProcessLimit = limits.max_processes;
        // CPU time in 100 ns units: a backstop behind the wall-clock timeout.
        extended.BasicLimitInformation.PerJobUserTimeLimit =
            i64::try_from(limits.timeout.as_nanos() / 100).unwrap_or(i64::MAX);
        extended.ProcessMemoryLimit = memory;
        extended.JobMemoryLimit = memory;
        job.set(JobObjectExtendedLimitInformation, &extended)?;
        // One processor's worth of cycles, the `--cpus 1.0` of the container
        // backend.
        let processors = std::thread::available_parallelism().map_or(1, |count| count.get());
        let mut cpu = JOBOBJECT_CPU_RATE_CONTROL_INFORMATION {
            ControlFlags: JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
            ..Default::default()
        };
        cpu.Anonymous.CpuRate = (10_000 / processors as u32).clamp(1, 10_000);
        job.set(JobObjectCpuRateControlInformation, &cpu)?;
        job.set(
            JobObjectBasicUIRestrictions,
            &JOBOBJECT_BASIC_UI_RESTRICTIONS {
                UIRestrictionsClass: JOB_OBJECT_UILIMIT_HANDLES
                    | JOB_OBJECT_UILIMIT_READCLIPBOARD
                    | JOB_OBJECT_UILIMIT_WRITECLIPBOARD
                    | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
                    | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
                    | JOB_OBJECT_UILIMIT_GLOBALATOMS
                    | JOB_OBJECT_UILIMIT_DESKTOP
                    | JOB_OBJECT_UILIMIT_EXITWINDOWS,
            },
        )?;
        Ok(job)
    }

    fn handle(&self) -> HANDLE {
        self.0.as_raw_handle() as HANDLE
    }

    fn set<T>(&self, class: JOBOBJECTINFOCLASS, value: &T) -> Result<(), String> {
        // SAFETY: `value` is the structure `class` names, valid for the call.
        let done = unsafe {
            SetInformationJobObject(
                self.handle(),
                class,
                (value as *const T).cast(),
                std::mem::size_of::<T>() as u32,
            )
        };
        if done == 0 {
            Err(os_error("a sandbox job limit could not be set"))
        } else {
            Ok(())
        }
    }

    fn active_processes(&self) -> Option<u32> {
        let mut accounting = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: the structure matches the information class.
        let done = unsafe {
            QueryInformationJobObject(
                self.handle(),
                JobObjectBasicAccountingInformation,
                (&mut accounting as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                null_mut(),
            )
        };
        (done != 0).then_some(accounting.ActiveProcesses)
    }

    /// Kill every process in the job and wait until none is left.
    fn terminate(&self) -> Result<(), String> {
        // SAFETY: a valid job handle.
        unsafe { TerminateJobObject(self.handle(), 1) };
        let deadline = Instant::now() + STOP_DEADLINE;
        loop {
            match self.active_processes() {
                Some(0) => return Ok(()),
                _ if Instant::now() >= deadline => {
                    return Err(
                        "sandbox cleanup could not be confirmed: processes remain in the job"
                            .into(),
                    )
                }
                _ => std::thread::sleep(Duration::from_millis(5)),
            }
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        if let Err(error) = self.terminate() {
            tracing::error!("{error}");
        }
    }
}

/// Everything needed to run one confined command.
#[derive(Debug, Clone)]
pub struct LaunchSpec<'a> {
    /// The agent sandbox's AppContainer.
    pub container: &'a AppContainer,
    /// Directory the command starts in, relative to the workspace and
    /// already resolved inside it; `None` starts in the workspace.
    pub working_dir: Option<&'a Path>,
    /// Program to execute: a name found in the system directories, or a path
    /// (relative to the workspace) inside the workspace or a system
    /// directory. Batch files are refused: they run through `cmd.exe`.
    pub program: &'a str,
    /// Arguments, quoted for the standard Windows command-line parser.
    pub arguments: &'a [String],
    /// Resource bounds.
    pub limits: ProcessLimits,
}

/// Quote one argument for `CommandLineToArgvW` and the C runtime.
fn push_argument(line: &mut String, argument: &str) {
    if !argument.is_empty() && !argument.contains([' ', '\t', '\n', '\x0b', '"']) {
        line.push_str(argument);
        return;
    }
    line.push('"');
    let mut backslashes = 0;
    for character in argument.chars() {
        match character {
            '\\' => backslashes += 1,
            '"' => {
                line.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                line.push('"');
                backslashes = 0;
            }
            _ => {
                line.extend(std::iter::repeat_n('\\', backslashes));
                line.push(character);
                backslashes = 0;
            }
        }
    }
    line.extend(std::iter::repeat_n('\\', backslashes * 2));
    line.push('"');
}

/// Directories every AppContainer process may read: the Windows directory
/// and the program directories.
fn default_readable_roots() -> impl Iterator<Item = PathBuf> {
    [Some(system_root())]
        .into_iter()
        .chain(
            ["ProgramFiles", "ProgramFiles(x86)"]
                .map(|variable| std::env::var_os(variable).map(PathBuf::from)),
        )
        .flatten()
        .filter_map(|root| std::fs::canonicalize(root).ok().map(|root| plain(&root)))
}

fn command_line(application: &Path, arguments: &[String]) -> String {
    let mut line = format!("\"{}\"", application.display());
    for argument in arguments {
        line.push(' ');
        push_argument(&mut line, argument);
    }
    line
}

/// The program's canonical path, `Ok(None)` when it does not exist. A bare
/// name is searched in the system directories, then in the directories of
/// `granted`; the program must lie in the workspace, a system or program
/// directory, or `granted`.
fn resolve_program(
    program: &str,
    workspace: &Path,
    granted: &[PathBuf],
) -> Result<Option<PathBuf>, String> {
    let given = Path::new(program);
    let bases: Vec<PathBuf> = if given.is_absolute() || program.contains(['\\', '/']) {
        vec![workspace.join(given)]
    } else {
        search_path()
            .into_iter()
            .chain(granted.iter().filter(|path| path.is_dir()).cloned())
            .map(|directory| directory.join(given))
            .collect()
    };
    let has_executable_extension = given.extension().is_some_and(|extension| {
        ["exe", "com"]
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    });
    let found = bases
        .into_iter()
        .flat_map(|base| {
            let mut candidates = Vec::new();
            if !has_executable_extension {
                for extension in [".exe", ".com"] {
                    let mut name = base.clone().into_os_string();
                    name.push(extension);
                    candidates.push(PathBuf::from(name));
                }
            }
            candidates.push(base);
            candidates
        })
        .find(|candidate| candidate.is_file());
    let Some(found) = found else {
        return Ok(None);
    };
    let application = plain(&std::fs::canonicalize(&found).map_err(|error| error.to_string())?);
    if application.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("bat") || extension.eq_ignore_ascii_case("cmd")
    }) {
        return Err(
            "batch files run through an implicit cmd.exe; run cmd.exe with /c explicitly".into(),
        );
    }
    let mut roots = std::iter::once(workspace.to_path_buf())
        .chain(granted.iter().cloned())
        .filter_map(|root| std::fs::canonicalize(root).ok().map(|root| plain(&root)))
        .chain(default_readable_roots());
    if !roots.any(|root| application.starts_with(root)) {
        return Err(format!(
            "{} is outside the workspace and the system program directories",
            application.display()
        ));
    }
    Ok(Some(application))
}

/// The command's environment: the system directories, a temporary
/// directory of its own, and the two profile locations Windows needs to
/// start an AppContainer process (it redirects them into the container's
/// folder; without them process creation fails with
/// `ERROR_ENVVAR_NOT_FOUND`), plus `extra` (a service's own variables).
/// Nothing else of the kernel's.
fn environment(container: &AppContainer, extra: &[(String, String)]) -> Vec<u16> {
    let root = system_root();
    let temporary = container
        .folder()
        .map(|folder| folder.join("Temp"))
        .filter(|folder| folder.is_dir())
        .unwrap_or_else(|| plain(&container.workspace));
    let drive = root
        .to_str()
        .and_then(|text| text.get(..2))
        .unwrap_or("C:")
        .to_string();
    let mut variables: Vec<(&str, OsString)> = vec![
        (
            "PATH",
            std::env::join_paths(search_path()).unwrap_or_default(),
        ),
        ("PATHEXT", ".COM;.EXE".into()),
        ("SystemDrive", drive.into()),
        ("SystemRoot", root.clone().into_os_string()),
        ("TEMP", temporary.clone().into_os_string()),
        ("TMP", temporary.into_os_string()),
        ("windir", root.into_os_string()),
    ];
    for name in ["LOCALAPPDATA", "USERPROFILE"] {
        if let Some(value) = std::env::var_os(name) {
            variables.push((name, value));
        }
    }
    for (name, value) in extra {
        if !variables
            .iter()
            .any(|(present, _)| present.eq_ignore_ascii_case(name))
        {
            variables.push((name, value.into()));
        }
    }
    // Windows expects the block sorted by name, ignoring case.
    variables.sort_by_key(|(name, _)| name.to_ascii_uppercase());
    let mut block = Vec::new();
    for (name, value) in variables {
        block.extend(OsStr::new(name).encode_wide());
        block.push(u16::from(b'='));
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    block
}

/// The attribute list of one `CreateProcessW` call.
struct Attributes(Vec<usize>);

impl Attributes {
    fn new(count: u32) -> Result<Self, String> {
        let mut size = 0usize;
        // SAFETY: a null list asks for the size.
        unsafe { InitializeProcThreadAttributeList(null_mut(), count, 0, &mut size) };
        let mut buffer = vec![0usize; size.div_ceil(std::mem::size_of::<usize>())];
        // SAFETY: the buffer holds at least `size` bytes, usize-aligned.
        if unsafe {
            InitializeProcThreadAttributeList(buffer.as_mut_ptr().cast(), count, 0, &mut size)
        } == 0
        {
            return Err(os_error("the process attributes could not be prepared"));
        }
        Ok(Self(buffer))
    }

    fn list(&mut self) -> *mut c_void {
        self.0.as_mut_ptr().cast()
    }

    /// # Safety
    /// `value` must stay valid until the process is created.
    unsafe fn set<T>(
        &mut self,
        attribute: u32,
        value: *const T,
        size: usize,
    ) -> Result<(), String> {
        if UpdateProcThreadAttribute(
            self.list(),
            0,
            attribute as usize,
            value.cast(),
            size,
            null_mut(),
            null(),
        ) == 0
        {
            return Err(os_error("a process attribute could not be set"));
        }
        Ok(())
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: the list was initialized in `new`.
        unsafe { DeleteProcThreadAttributeList(self.list()) };
    }
}

fn inheritable(handle: HANDLE) -> Result<HANDLE, String> {
    // SAFETY: a valid handle owned by the caller.
    if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
        return Err(os_error("a standard handle could not be prepared"));
    }
    Ok(handle)
}

/// What one process start adds to a [`LaunchSpec`]: standard input (the
/// null device when `None`), granted paths and extra variables.
#[derive(Default)]
struct Extras<'a> {
    stdin: Option<std::io::PipeReader>,
    granted: &'a [PathBuf],
    environment: &'a [(String, String)],
}

/// Start the command suspended inside the AppContainer, place it in `job`,
/// then let it run. Exactly the three standard handles are inherited.
/// `Ok(None)` when the program does not exist.
fn spawn(
    spec: &LaunchSpec<'_>,
    job: &Job,
    stdout: std::io::PipeWriter,
    stderr: std::io::PipeWriter,
    extras: Extras<'_>,
) -> Result<Option<OwnedHandle>, String> {
    let workspace = plain(&spec.container.workspace);
    let Some(application) = resolve_program(spec.program, &workspace, extras.granted)? else {
        return Ok(None);
    };
    let application_name = wide(&application);
    let mut line = wide(command_line(&application, spec.arguments));
    let environment = environment(spec.container, extras.environment);
    let directory = wide(
        spec.working_dir
            .map_or_else(|| workspace.clone(), |directory| workspace.join(directory)),
    );
    let input: OwnedHandle = match extras.stdin {
        Some(pipe) => pipe.into(),
        None => std::fs::File::open("NUL")
            .map_err(|error| error.to_string())?
            .into(),
    };
    let handles = [
        inheritable(input.as_raw_handle() as HANDLE)?,
        inheritable(stdout.as_raw_handle() as HANDLE)?,
        inheritable(stderr.as_raw_handle() as HANDLE)?,
    ];
    let capabilities = SECURITY_CAPABILITIES {
        AppContainerSid: spec.container.sid(),
        Capabilities: null_mut(),
        CapabilityCount: 0,
        Reserved: 0,
    };
    let mut attributes = Attributes::new(2)?;
    // SAFETY: `capabilities` and `handles` outlive CreateProcessW below.
    unsafe {
        attributes.set(
            PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
            &capabilities,
            std::mem::size_of::<SECURITY_CAPABILITIES>(),
        )?;
        attributes.set(
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
            handles.as_ptr(),
            std::mem::size_of_val(&handles),
        )?;
    }
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = handles[0];
    startup.StartupInfo.hStdOutput = handles[1];
    startup.StartupInfo.hStdError = handles[2];
    startup.lpAttributeList = attributes.list();
    let mut information = PROCESS_INFORMATION::default();
    // SAFETY: every pointer refers to a live, NUL-terminated buffer or a
    // structure initialized above.
    let created = unsafe {
        CreateProcessW(
            application_name.as_ptr(),
            line.as_mut_ptr(),
            null(),
            null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT
                | CREATE_SUSPENDED
                | CREATE_UNICODE_ENVIRONMENT
                | CREATE_NO_WINDOW,
            environment.as_ptr().cast(),
            directory.as_ptr(),
            &startup.StartupInfo,
            &mut information,
        )
    };
    let error = std::io::Error::last_os_error();
    // The child has its own copies now.
    drop((attributes, input, stdout, stderr));
    if created == 0 {
        return Err(format!("cannot execute {}: {error}", spec.program));
    }
    // SAFETY: fresh handles owned by nothing else.
    let (process, thread) = unsafe {
        (
            OwnedHandle::from_raw_handle(information.hProcess as RawHandle),
            OwnedHandle::from_raw_handle(information.hThread as RawHandle),
        )
    };
    // SAFETY: valid job and process handles.
    if unsafe { AssignProcessToJobObject(job.handle(), process.as_raw_handle() as HANDLE) } == 0 {
        let error = os_error("the command could not be placed in its job");
        // SAFETY: the suspended process this call created.
        unsafe { TerminateProcess(process.as_raw_handle() as HANDLE, 1) };
        return Err(error);
    }
    // SAFETY: the suspended main thread this call created.
    if unsafe { ResumeThread(thread.as_raw_handle() as HANDLE) } == u32::MAX {
        return Err(os_error("the command could not be started"));
    }
    Ok(Some(process))
}

fn exit_code(process: &OwnedHandle) -> Option<u32> {
    let mut code = 0;
    // SAFETY: a valid process handle.
    (unsafe { GetExitCodeProcess(process.as_raw_handle() as HANDLE, &mut code) } != 0)
        .then_some(code)
}

fn read_capped(reader: std::io::PipeReader, cap: u64, stream: &str) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    reader
        .take(cap + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| format!("sandbox {stream} could not be read"))?;
    if bytes.len() as u64 > cap {
        return Err(format!("sandbox {stream} exceeded the {cap}-byte limit"));
    }
    Ok(bytes)
}

async fn joined<T: Send + 'static>(
    task: tokio::task::JoinHandle<Result<T, String>>,
) -> Result<T, String> {
    task.await
        .map_err(|_| "sandbox worker failed".to_string())?
}

/// Run one command in the agent's AppContainer and a fresh job, and return
/// `{stdout, stderr, exit_code, sandbox}`.
///
/// The command is executed by argv (no shell) with a fixed environment, no
/// standard input, no network, access to its workspace only (protected
/// entries read-only), and the limits in `spec.limits`. When it exits,
/// times out, overflows an output cap or is cancelled, every process in its
/// job is killed before this returns.
pub async fn execute(spec: LaunchSpec<'_>) -> Result<serde_json::Value, String> {
    spec.container.protect()?;
    let job = Job::create(&spec.limits)?;
    let pipe = || std::io::pipe().map_err(|error| format!("sandbox pipe: {error}"));
    let (stdout_read, stdout_write) = pipe()?;
    let (stderr_read, stderr_write) = pipe()?;
    let Some(process) = spawn(&spec, &job, stdout_write, stderr_write, Extras::default())? else {
        return Ok(serde_json::json!({
            "stdout": "",
            "stderr": format!("starlings-sandbox: cannot execute {}: not found\n", spec.program),
            "exit_code": 127,
            "sandbox": {"backend": "appcontainer", "network": "none"},
        }));
    };
    let cap = spec.limits.max_output_bytes;
    let stdout = tokio::task::spawn_blocking(move || read_capped(stdout_read, cap, "stdout"));
    let stderr = tokio::task::spawn_blocking(move || read_capped(stderr_read, cap, "stderr"));
    let exited = tokio::task::spawn_blocking(move || {
        // SAFETY: a valid process handle owned by this task.
        unsafe { WaitForSingleObject(process.as_raw_handle() as HANDLE, INFINITE) };
        exit_code(&process).ok_or_else(|| "sandbox execution failed".to_string())
    });
    let command = async {
        let code = joined(exited).await?;
        // The command is done; nothing it started outlives it.
        job.terminate()?;
        Ok::<_, String>(code)
    };
    let run = async { tokio::try_join!(command, joined(stdout), joined(stderr)) };
    let outcome = match tokio::time::timeout(spec.limits.timeout, run).await {
        Ok(outcome) => outcome,
        Err(_) => Err(format!(
            "sandbox execution timed out after {} seconds",
            spec.limits.timeout.as_secs_f64()
        )),
    };
    let (code, out, err) = match outcome {
        Ok(finished) => finished,
        Err(error) => {
            job.terminate()?;
            return Err(error);
        }
    };
    Ok(serde_json::json!({
        "stdout": super::decode(out, "stdout")?,
        "stderr": super::decode(err, "stderr")?,
        "exit_code": code as i32,
        "sandbox": {"backend": "appcontainer", "network": "none"},
    }))
}

/// What starts a long-lived server (an MCP server speaking over standard
/// input and output) in its own AppContainer and job.
pub struct ServiceSpec<'a> {
    /// The server's private directory: the only place it may write.
    pub workspace: &'a Path,
    /// An absolute path, or a name found in the system directories or the
    /// directories of `readonly_paths`.
    pub program: &'a str,
    /// Arguments, quoted for the standard Windows command-line parser.
    pub arguments: &'a [String],
    /// Memory and process bounds; the timeout and output caps do not apply.
    pub limits: ProcessLimits,
    /// Host paths the server may read and execute (granted to this
    /// container only, revoked when it stops).
    pub readonly_paths: &'a [PathBuf],
    /// Variables added to the fixed environment.
    pub environment: &'a [(String, String)],
}

/// A running service. Dropping it kills every process in its job, then
/// revokes the container's grants and deletes its profile.
pub struct Service {
    // Field order is drop order: the processes go before their grants.
    _job: Job,
    _process: OwnedHandle,
    _container: AppContainer,
}

/// Start a long-lived server in a fresh AppContainer without capabilities
/// (no network) and a job without a CPU-time limit. Returns the service and
/// the server's standard input, output and error.
pub fn spawn_service(
    spec: ServiceSpec<'_>,
) -> Result<
    (
        Service,
        std::io::PipeWriter,
        std::io::PipeReader,
        std::io::PipeReader,
    ),
    String,
> {
    let container = AppContainer::create(spec.workspace)?;
    let mut granted: Vec<PathBuf> = spec.readonly_paths.to_vec();
    if Path::new(spec.program).is_absolute() {
        granted.push(PathBuf::from(spec.program));
    }
    for path in &granted {
        container.grant_read(path)?;
    }
    let job = Job::new(&spec.limits, false)?;
    let pipe = || std::io::pipe().map_err(|error| format!("sandbox pipe: {error}"));
    let (stdin_read, stdin_write) = pipe()?;
    let (stdout_read, stdout_write) = pipe()?;
    let (stderr_read, stderr_write) = pipe()?;
    let launch = LaunchSpec {
        container: &container,
        working_dir: None,
        program: spec.program,
        arguments: spec.arguments,
        limits: spec.limits.clone(),
    };
    let process = spawn(
        &launch,
        &job,
        stdout_write,
        stderr_write,
        Extras {
            stdin: Some(stdin_read),
            granted: &granted,
            environment: spec.environment,
        },
    )?
    .ok_or_else(|| {
        format!(
            "MCP server command {} was not found (give an absolute path, or a name in the system directories or in a read-only directory)",
            spec.program
        )
    })?;
    Ok((
        Service {
            _job: job,
            _process: process,
            _container: container,
        },
        stdin_write,
        stdout_read,
        stderr_read,
    ))
}

fn self_test() -> Result<(), String> {
    let workspace = std::env::temp_dir().join(format!(
        "starlings-sandbox-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir(&workspace).map_err(|error| error.to_string())?;
    let probe = || -> Result<(), String> {
        let container = AppContainer::create(&workspace)?;
        let job = Job::create(&ProcessLimits::default())?;
        let pipe = || std::io::pipe().map_err(|error| error.to_string());
        let ((_out, stdout), (_err, stderr)) = (pipe()?, pipe()?);
        let arguments = ["/d".to_string(), "/c".into(), "exit 7".into()];
        let spec = LaunchSpec {
            container: &container,
            working_dir: None,
            program: "cmd.exe",
            arguments: &arguments,
            limits: ProcessLimits::default(),
        };
        let process = spawn(&spec, &job, stdout, stderr, Extras::default())?
            .ok_or("cmd.exe was not found")?;
        // SAFETY: a valid process handle.
        if unsafe { WaitForSingleObject(process.as_raw_handle() as HANDLE, 30_000) }
            != WAIT_OBJECT_0
        {
            return Err("the probe command did not finish".into());
        }
        match exit_code(&process) {
            Some(7) => Ok(()),
            code => Err(format!(
                "the probe command ended with {code:?} instead of 7"
            )),
        }
    };
    let result = probe();
    let _ = std::fs::remove_dir_all(&workspace);
    result
}

/// Prove once per process that this host can create AppContainer profiles,
/// grant them a directory, and run a command inside one and a job. There is
/// no unconfined fallback.
pub fn availability(_settings: &ProcessSandboxSettings) -> Result<(), String> {
    static PROBED: OnceLock<Result<(), String>> = OnceLock::new();
    PROBED
        .get_or_init(|| {
            self_test().map_err(|reason| {
                format!("process sandbox unavailable: the AppContainer self-test failed: {reason}")
            })
        })
        .clone()
}

fn process_alive(pid: u32) -> bool {
    // SAFETY: the handle, when opened, is closed below.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return GetLastError() == ERROR_ACCESS_DENIED;
        }
        let mut code = 0;
        let queried = GetExitCodeProcess(handle, &mut code);
        CloseHandle(handle);
        queried != 0 && code == STILL_ACTIVE as u32
    }
}

/// Names of this user's Starlings AppContainer profiles.
fn profiles() -> Vec<String> {
    let mut names = Vec::new();
    let key_name = wide(MAPPINGS_KEY);
    let moniker = wide("Moniker");
    let mut key: HKEY = null_mut();
    // SAFETY: every buffer is sized as passed; the key is closed below.
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, key_name.as_ptr(), 0, KEY_READ, &mut key)
            != ERROR_SUCCESS
        {
            return names;
        }
        for index in 0.. {
            let mut sid = [0u16; 256];
            let mut length = sid.len() as u32;
            if RegEnumKeyExW(
                key,
                index,
                sid.as_mut_ptr(),
                &mut length,
                null(),
                null_mut(),
                null_mut(),
                null_mut(),
            ) != ERROR_SUCCESS
            {
                break;
            }
            let mut value = [0u16; 512];
            let mut size = std::mem::size_of_val(&value) as u32;
            if RegGetValueW(
                key,
                sid.as_ptr(),
                moniker.as_ptr(),
                RRF_RT_REG_SZ,
                null_mut(),
                value.as_mut_ptr().cast(),
                &mut size,
            ) == ERROR_SUCCESS
            {
                let text = String::from_utf16_lossy(&value[..size as usize / 2]);
                let text = text.trim_end_matches('\0');
                if text.starts_with(PROFILE_PREFIX) {
                    names.push(text.to_string());
                }
            }
        }
        RegCloseKey(key);
    }
    names
}

/// Delete AppContainer profiles left by a kernel process that is gone. Its
/// commands died with it: their job was closed with the process. Returns
/// how many profiles were deleted.
pub fn reconcile_orphans() -> usize {
    profiles()
        .into_iter()
        .filter(|name| {
            name.strip_prefix(PROFILE_PREFIX)
                .and_then(|rest| rest.split_once('.'))
                .and_then(|(pid, _)| pid.parse::<u32>().ok())
                .is_some_and(|pid| !process_alive(pid))
        })
        .filter(|name| {
            let name = wide(name);
            // SAFETY: NUL-terminated profile name.
            unsafe { DeleteAppContainerProfile(name.as_ptr()) >= 0 }
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_quoted_for_the_standard_parser() {
        let mut line = String::new();
        for argument in [
            "plain",
            "",
            "a b",
            "say \"hi\"",
            r"dir\",
            r"a\\b c",
            "&|<>^%PATH%",
        ] {
            line.push(' ');
            push_argument(&mut line, argument);
        }
        assert_eq!(
            line,
            r#" plain "" "a b" "say \"hi\"" dir\ "a\\b c" &|<>^%PATH%"#
        );
        let mut trailing = String::new();
        push_argument(&mut trailing, r"C:\dir with space\");
        assert_eq!(trailing, r#""C:\dir with space\\""#);
    }

    #[test]
    fn verbatim_drive_paths_become_plain() {
        assert_eq!(
            plain(Path::new(r"\\?\C:\work\ws")),
            PathBuf::from(r"C:\work\ws")
        );
        assert_eq!(
            plain(Path::new(r"\\?\UNC\server\share")),
            PathBuf::from(r"\\?\UNC\server\share")
        );
    }
}
