//! `--runtime` on Windows.
//!
//! The host process is this program itself, started as
//! `jarona-decompile --runtime-host <gadget.dll>`: it loads the gadget,
//! which runs the script, and sleeps ([`host`]).  Unless the network is
//! allowed, it runs in an AppContainer that has no capabilities: no
//! network, no access to the user's files.  The container can only read
//! its own folder (`%LOCALAPPDATA%\Packages\<name>\AC`), so the program,
//! the gadget and the script are copied there.  Neither needs
//! administrator rights.
//!
//! The memory is then read with `VirtualQueryEx` / `ReadProcessMemory`.

use std::ffi::{c_void, OsStr};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};

use super::{stage, Options, TempDir};
use crate::bytecode::heap::Image;

type Handle = *mut c_void;

#[repr(C)]
struct StartupInfoW {
    cb: u32,
    reserved: *mut u16,
    desktop: *mut u16,
    title: *mut u16,
    x: u32,
    y: u32,
    x_size: u32,
    y_size: u32,
    x_count_chars: u32,
    y_count_chars: u32,
    fill_attribute: u32,
    flags: u32,
    show_window: u16,
    cb_reserved2: u16,
    reserved2: *mut u8,
    std_input: Handle,
    std_output: Handle,
    std_error: Handle,
}

#[repr(C)]
struct StartupInfoExW {
    info: StartupInfoW,
    attribute_list: *mut c_void,
}

#[repr(C)]
struct ProcessInformation {
    process: Handle,
    thread: Handle,
    pid: u32,
    tid: u32,
}

#[repr(C)]
struct SecurityCapabilities {
    app_container_sid: *mut c_void,
    capabilities: *mut c_void,
    capability_count: u32,
    reserved: u32,
}

#[repr(C)]
struct MemoryBasicInformation {
    base: usize,
    allocation_base: usize,
    allocation_protect: u32,
    #[cfg(target_pointer_width = "64")]
    partition_id: u16,
    region_size: usize,
    state: u32,
    protect: u32,
    kind: u32,
}

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryW(name: *const u16) -> Handle;
    fn CreateProcessW(
        application: *const u16,
        command_line: *mut u16,
        process_attributes: *const c_void,
        thread_attributes: *const c_void,
        inherit_handles: i32,
        flags: u32,
        environment: *const c_void,
        directory: *const u16,
        startup: *const StartupInfoW,
        info: *mut ProcessInformation,
    ) -> i32;
    fn InitializeProcThreadAttributeList(list: *mut c_void, count: u32, flags: u32, size: *mut usize) -> i32;
    fn UpdateProcThreadAttribute(
        list: *mut c_void,
        flags: u32,
        attribute: usize,
        value: *const c_void,
        size: usize,
        previous: *mut c_void,
        returned: *mut usize,
    ) -> i32;
    fn DeleteProcThreadAttributeList(list: *mut c_void);
    fn VirtualQueryEx(process: Handle, address: *const c_void, info: *mut MemoryBasicInformation, len: usize) -> usize;
    fn ReadProcessMemory(process: Handle, address: *const c_void, buf: *mut c_void, n: usize, read: *mut usize) -> i32;
    fn TerminateProcess(process: Handle, code: u32) -> i32;
    fn WaitForSingleObject(handle: Handle, ms: u32) -> u32;
    fn GetExitCodeProcess(process: Handle, code: *mut u32) -> i32;
    fn CloseHandle(handle: Handle) -> i32;
    fn SetHandleInformation(handle: Handle, mask: u32, flags: u32) -> i32;
    fn LocalFree(p: *mut c_void) -> *mut c_void;
}

#[link(name = "userenv")]
extern "system" {
    fn CreateAppContainerProfile(
        name: *const u16,
        display_name: *const u16,
        description: *const u16,
        capabilities: *const c_void,
        count: u32,
        sid: *mut *mut c_void,
    ) -> i32;
    fn DeriveAppContainerSidFromAppContainerName(name: *const u16, sid: *mut *mut c_void) -> i32;
    fn DeleteAppContainerProfile(name: *const u16) -> i32;
    fn GetAppContainerFolderPath(sid: *const u16, path: *mut *mut u16) -> i32;
}

#[link(name = "advapi32")]
extern "system" {
    fn ConvertSidToStringSidW(sid: *mut c_void, string: *mut *mut u16) -> i32;
    fn FreeSid(sid: *mut c_void) -> *mut c_void;
}

#[link(name = "ole32")]
extern "system" {
    fn CoTaskMemFree(p: *mut c_void);
}

const EXTENDED_STARTUPINFO_PRESENT: u32 = 0x0008_0000;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const STARTF_USESTDHANDLES: u32 = 0x100;
const HANDLE_FLAG_INHERIT: u32 = 1;
const PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES: usize = 0x0002_0009;
const MEM_COMMIT: u32 = 0x1000;
const PAGE_GUARD: u32 = 0x100;
const WRITABLE: u32 = 0x04 | 0x08 | 0x40 | 0x80; // read-write, write-copy, and their executable forms
const WAIT_OBJECT_0: u32 = 0;
const E_ALREADY_EXISTS: i32 = 0x8007_00b7_u32 as i32;

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}

/// A NUL-terminated wide string returned by Windows.
unsafe fn from_wide(p: *const u16) -> std::ffi::OsString {
    let mut n = 0;
    while *p.add(n) != 0 {
        n += 1;
    }
    std::ffi::OsString::from_wide(std::slice::from_raw_parts(p, n))
}

/// `--runtime-host`: load the gadget and wait to be ended.
pub fn host(dll: &OsStr) -> ! {
    let name = wide(dll);
    // SAFETY: a NUL-terminated path
    if unsafe { LoadLibraryW(name.as_ptr()) }.is_null() {
        eprintln!("error: cannot load {}: {}", Path::new(dll).display(), std::io::Error::last_os_error());
        std::process::exit(3);
    }
    loop {
        std::thread::sleep(std::time::Duration::from_secs(3600));
    }
}

/// An AppContainer profile, deleted when dropped.
struct Container {
    name: Vec<u16>,
    sid: *mut c_void,
    folder: PathBuf,
}

impl Container {
    fn new() -> Result<Container, String> {
        let name = wide(OsStr::new(&format!("jarona.runtime.{}", std::process::id())));
        let display = wide(OsStr::new("JARONA runtime"));
        let mut sid = std::ptr::null_mut();
        // SAFETY: NUL-terminated strings; `sid` receives an allocated SID
        let mut hr = unsafe {
            CreateAppContainerProfile(name.as_ptr(), display.as_ptr(), display.as_ptr(), std::ptr::null(), 0, &mut sid)
        };
        if hr == E_ALREADY_EXISTS {
            // SAFETY: as above
            hr = unsafe { DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &mut sid) };
        }
        if hr < 0 || sid.is_null() {
            return Err(format!(
                "cannot make an AppContainer to keep the script off the network (error 0x{hr:08x}): pass \
                 --allow-network to run it anyway"
            ));
        }
        let mut c = Container { name, sid, folder: PathBuf::new() };
        let mut text = std::ptr::null_mut();
        // SAFETY: a valid SID; the string is freed with LocalFree
        if unsafe { ConvertSidToStringSidW(c.sid, &mut text) } == 0 {
            return Err(format!("AppContainer: {}", std::io::Error::last_os_error()));
        }
        let mut folder = std::ptr::null_mut();
        // SAFETY: a NUL-terminated SID string; the path is freed with CoTaskMemFree
        let hr = unsafe { GetAppContainerFolderPath(text, &mut folder) };
        unsafe { LocalFree(text.cast()) };
        if hr < 0 || folder.is_null() {
            return Err(format!("AppContainer: no folder (error 0x{hr:08x})"));
        }
        // SAFETY: a NUL-terminated string from Windows
        c.folder = PathBuf::from(unsafe { from_wide(folder) });
        unsafe { CoTaskMemFree(folder.cast()) };
        Ok(c)
    }
}

impl Drop for Container {
    fn drop(&mut self) {
        // SAFETY: the profile and the SID made in `new`
        unsafe {
            DeleteAppContainerProfile(self.name.as_ptr());
            FreeSid(self.sid);
        }
    }
}

/// A started host process, ended when dropped.
struct Process(ProcessInformation);

impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: handles from CreateProcessW
        unsafe {
            TerminateProcess(self.0.process, 1);
            WaitForSingleObject(self.0.process, 5000);
            CloseHandle(self.0.thread);
            CloseHandle(self.0.process);
        }
    }
}

/// Start `exe --runtime-host dll`, its output into `console`, inside
/// `container` if given.
fn spawn(exe: &Path, dll: &Path, console: &std::fs::File, container: Option<&Container>) -> Result<Process, String> {
    let mut line = wide(OsStr::new(&format!("\"{}\" --runtime-host \"{}\"", exe.display(), dll.display())));
    let out = console.as_raw_handle() as Handle;
    // SAFETY: a file handle of ours
    if unsafe { SetHandleInformation(out, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
        return Err(format!("cannot start the runtime: {}", std::io::Error::last_os_error()));
    }
    // SAFETY: zero is a valid value of these plain C structures
    let mut si: StartupInfoExW = unsafe { std::mem::zeroed() };
    si.info.cb = std::mem::size_of::<StartupInfoW>() as u32;
    si.info.flags = STARTF_USESTDHANDLES;
    si.info.std_output = out;
    si.info.std_error = out;
    let mut flags = CREATE_NO_WINDOW;

    let mut caps = SecurityCapabilities {
        app_container_sid: std::ptr::null_mut(),
        capabilities: std::ptr::null_mut(),
        capability_count: 0,
        reserved: 0,
    };
    let mut list: Vec<u64> = Vec::new();
    if let Some(c) = container {
        caps.app_container_sid = c.sid;
        let mut size = 0usize;
        // SAFETY: the documented size query (fails with the size set)
        unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size) };
        list = vec![0u64; size.div_ceil(8)];
        let p = list.as_mut_ptr().cast::<c_void>();
        // SAFETY: `list` is `size` bytes, 8-aligned; `caps` outlives the call to CreateProcessW
        let ok = unsafe {
            InitializeProcThreadAttributeList(p, 1, 0, &mut size) != 0
                && UpdateProcThreadAttribute(
                    p,
                    0,
                    PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
                    (&caps as *const SecurityCapabilities).cast(),
                    std::mem::size_of::<SecurityCapabilities>(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                ) != 0
        };
        if !ok {
            return Err(format!("AppContainer: {}", std::io::Error::last_os_error()));
        }
        si.info.cb = std::mem::size_of::<StartupInfoExW>() as u32;
        si.attribute_list = p;
        flags |= EXTENDED_STARTUPINFO_PRESENT;
    }
    let dir = wide(dll.parent().unwrap_or(Path::new(".")).as_os_str());
    // SAFETY: zero is a valid ProcessInformation
    let mut pi: ProcessInformation = unsafe { std::mem::zeroed() };
    // SAFETY: NUL-terminated strings, a writable command line, valid structures
    let ok = unsafe {
        CreateProcessW(
            std::ptr::null(),
            line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
            flags,
            std::ptr::null(),
            dir.as_ptr(),
            &si.info,
            &mut pi,
        )
    };
    let err = std::io::Error::last_os_error();
    if !list.is_empty() {
        // SAFETY: initialized above
        unsafe { DeleteProcThreadAttributeList(list.as_mut_ptr().cast()) };
    }
    if ok == 0 {
        return Err(format!("cannot start the runtime: {err}"));
    }
    Ok(Process(pi))
}

/// Every committed, writable range of `process`, as a memory image.
fn read_process(process: Handle) -> Result<Image, String> {
    let mut data = Vec::new();
    let mut map = String::new();
    let mut addr = 0usize;
    loop {
        // SAFETY: zero is a valid value; VirtualQueryEx fills it
        let mut mbi: MemoryBasicInformation = unsafe { std::mem::zeroed() };
        let n = std::mem::size_of::<MemoryBasicInformation>();
        // SAFETY: a process handle with query rights, a buffer of `n` bytes
        if unsafe { VirtualQueryEx(process, addr as *const c_void, &mut mbi, n) } != n || mbi.region_size == 0 {
            break;
        }
        let len = mbi.region_size;
        if mbi.state == MEM_COMMIT && mbi.protect & WRITABLE != 0 && mbi.protect & PAGE_GUARD == 0 && len <= 1 << 30 {
            let start = data.len();
            data.resize(start + len, 0);
            let mut got = 0usize;
            // SAFETY: `len` writable bytes at `start`
            let ok = unsafe {
                ReadProcessMemory(process, mbi.base as *const c_void, data[start..].as_mut_ptr().cast(), len, &mut got)
            };
            if ok == 0 || got != len {
                data.truncate(start);
            } else {
                map.push_str(&format!("0x{start:x} 0x{:x} {len} rw-\n", mbi.base));
            }
        }
        match mbi.base.checked_add(len) {
            Some(next) if next > addr => addr = next,
            _ => break,
        }
    }
    if map.is_empty() {
        return Err("could not read the memory of the runtime".into());
    }
    Image::from_dump(data, &map)
}

/// Host `gadget` running `script`, read the memory after `opts.wait`.
/// Returns the image and what the process printed.
pub(super) fn host_and_read(
    gadget: &Path,
    script: &Path,
    opts: &Options,
) -> Result<(Result<Vec<Image>, String>, String), String> {
    let container = if opts.allow_network { None } else { Some(Container::new()?) };
    let parent = container.as_ref().map_or_else(std::env::temp_dir, |c| c.folder.clone());
    let tmp = TempDir::new(&parent)?;
    // inside the container, every file must be a copy in its folder (a hard
    // link would keep the original's permissions)
    let lib = stage(&tmp.0, gadget, script, container.is_none(), opts.config_name.as_deref())?;
    let me = std::env::current_exe().map_err(|e| format!("cannot find this program: {e}"))?;
    let exe = if container.is_some() {
        let copy = tmp.0.join("jarona-host.exe");
        std::fs::copy(&me, &copy).map_err(|e| format!("{}: {e}", copy.display()))?;
        copy
    } else {
        me
    };
    let console_path = tmp.0.join("console.txt");
    let console = std::fs::File::create(&console_path).map_err(|e| e.to_string())?;
    let child = spawn(&exe, &lib, &console, container.as_ref())?;

    std::thread::sleep(opts.wait);
    let result = {
        // SAFETY: the process handle of `child`
        if unsafe { WaitForSingleObject(child.0.process, 0) } == WAIT_OBJECT_0 {
            let mut code = 0u32;
            unsafe { GetExitCodeProcess(child.0.process, &mut code) };
            Err(format!("the runtime ended early (exit code {code})"))
        } else {
            read_process(child.0.process).map(|image| vec![image])
        }
    };
    drop(child);
    drop(console);
    let text = std::fs::read(&console_path).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    drop(tmp);
    drop(container);
    Ok((result, text))
}
