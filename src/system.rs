//! Everything we ask Windows, and the one thing we do to other programs: freeze and unfreeze.

use std::collections::HashSet;
use std::ffi::c_void;

use windows::core::{s, w, Interface, Result, BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Closes the handle when dropped.
pub struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { _ = CloseHandle(self.0) }
    }
}

fn open(pid: u32, access: PROCESS_ACCESS_RIGHTS) -> Result<Owned> {
    unsafe { OpenProcess(access, false, pid).map(Owned) }
}

/// Free and total memory, in bytes.
pub fn memory() -> (u64, u64) {
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // If this fails the numbers are 0 and 0, which never counts as short.
    unsafe { _ = GlobalMemoryStatusEx(&mut m) };
    (m.ullAvailPhys, m.ullTotalPhys)
}

pub struct Process {
    pub pid: u32,
    pub parent: u32,
    pub exe: String,
}

pub fn processes() -> Result<Vec<Process>> {
    let mut all = vec![];
    unsafe {
        let snapshot = Owned(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?);
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot.0, &mut e);
        while more.is_ok() {
            let end = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            let exe = String::from_utf16_lossy(&e.szExeFile[..end]);
            all.push(Process { pid: e.th32ProcessID, parent: e.th32ParentProcessID, exe });
            more = Process32NextW(snapshot.0, &mut e);
        }
    }
    Ok(all)
}

/// When a process started. Windows reuses process numbers, so this tells a real parent from a stranger.
pub fn started(pid: u32) -> Option<u64> {
    let p = open(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    let [mut start, mut a, mut b, mut c] = [FILETIME::default(); 4];
    unsafe { GetProcessTimes(p.0, &mut start, &mut a, &mut b, &mut c).ok()? };
    Some((start.dwHighDateTime as u64) << 32 | start.dwLowDateTime as u64)
}

/// The full path of a program.
pub fn path(pid: u32) -> Option<String> {
    let p = open(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    let mut buffer = [0u16; 1024];
    let mut len = buffer.len() as u32;
    unsafe { QueryFullProcessImageNameW(p.0, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut len).ok()? };
    Some(String::from_utf16_lossy(&buffer[..len as usize]))
}

/// Cumulative read and write bytes, including file and network I/O.
pub fn io_bytes(pid: u32) -> Option<(u64, u64)> {
    let mut io = IO_COUNTERS::default();
    let p = open(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    unsafe { GetProcessIoCounters(p.0, &mut io).ok()? };
    Some((io.ReadTransferCount, io.WriteTransferCount))
}

/// Memory only this process uses that is in RAM now, in bytes.
pub fn private_ram(pid: u32) -> u64 {
    let mut m =
        PROCESS_MEMORY_COUNTERS_EX2 { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32, ..Default::default() };
    match open(pid, PROCESS_QUERY_LIMITED_INFORMATION) {
        Ok(p) if unsafe { GetProcessMemoryInfo(p.0, &mut m as *mut _ as *mut _, m.cb) }.is_ok() => {
            m.PrivateWorkingSetSize as u64
        }
        _ => 0,
    }
}

/// Is this the process that does the networking for a Chrome, Electron or WebView2 app?
pub fn is_network_helper(pid: u32) -> bool {
    type Query = unsafe extern "system" fn(HANDLE, i32, *mut c_void, u32, *mut u32) -> i32;
    const COMMAND_LINE: i32 = 60;
    let Ok(p) = open(pid, PROCESS_QUERY_LIMITED_INFORMATION) else { return false };
    // A UNICODE_STRING followed by its text.
    let mut buffer = vec![0u64; 8192];
    let size = buffer.len() * 8;
    unsafe {
        let Some(f) =
            GetModuleHandleW(w!("ntdll")).ok().and_then(|m| GetProcAddress(m, s!("NtQueryInformationProcess")))
        else {
            return false;
        };
        let query: Query = std::mem::transmute(f);
        if query(p.0, COMMAND_LINE, buffer.as_mut_ptr().cast(), size as u32, &mut 0) != 0 {
            return false;
        }
        let text = std::slice::from_raw_parts(
            buffer.as_ptr().add(2).cast::<u16>(),
            *buffer.as_ptr().cast::<u16>() as usize / 2,
        );
        String::from_utf16_lossy(text).contains("network.mojom.NetworkService")
    }
}

#[derive(Default)]
pub struct Windows {
    /// Processes that own any window at all. Freezing one of these would make other programs wait for it.
    pub owners: HashSet<u32>,
    /// Processes with a window a person can open, even if it is minimized now.
    pub openable: HashSet<u32>,
    /// Processes with a window that can be seen, or that is in front.
    pub in_view: HashSet<u32>,
}

pub fn owner(window: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    pid
}

unsafe extern "system" fn collect(window: HWND, list: LPARAM) -> BOOL {
    (*(list.0 as *mut Vec<HWND>)).push(window);
    true.into()
}

pub fn windows() -> Windows {
    let mut found = Windows::default();
    let mut top: Vec<HWND> = vec![];
    unsafe {
        _ = EnumWindows(Some(collect), LPARAM(&mut top as *mut _ as isize));
        for w in top {
            let pid = owner(w);
            found.owners.insert(pid);
            let mut children: Vec<HWND> = vec![];
            _ = EnumChildWindows(Some(w), Some(collect), LPARAM(&mut children as *mut _ as isize));
            found.owners.extend(children.into_iter().map(owner));
            let style = |which| GetWindowLongW(w, which) as u32;
            // Not IsWindowVisible: it always says no where there is no screen, as in our checks.
            if style(GWL_STYLE) & WS_VISIBLE.0 != 0 && style(GWL_EXSTYLE) & WS_EX_TOOLWINDOW.0 == 0 {
                found.openable.insert(pid);
                if can_be_seen(w) {
                    found.in_view.insert(pid);
                }
            }
        }
        found.in_view.insert(owner(GetForegroundWindow()));
    }
    found
}

/// Looks at 49 points of the window and asks which window is on top there.
fn can_be_seen(w: HWND) -> bool {
    let (mut r, mut hidden) = (RECT::default(), 0u32);
    unsafe {
        _ = DwmGetWindowAttribute(w, DWMWA_CLOAKED, &mut hidden as *mut _ as *mut _, 4);
        if hidden != 0 || IsIconic(w).as_bool() || GetWindowRect(w, &mut r).is_err() {
            return false;
        }
        (0..49).any(|i| {
            let x = r.left + (r.right - r.left) * (2 * (i % 7) + 1) / 14;
            let y = r.top + (r.bottom - r.top) * (2 * (i / 7) + 1) / 14;
            GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT) == w
        })
    }
}

/// Processes that play sound or record it.
pub fn using_sound() -> Result<HashSet<u32>> {
    let mut pids = HashSet::new();
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = all.EnumAudioEndpoints(eAll, DEVICE_STATE_ACTIVE)?;
        for i in 0..devices.GetCount()? {
            let manager: IAudioSessionManager2 = devices.Item(i)?.Activate(CLSCTX_ALL, None)?;
            let sessions = manager.GetSessionEnumerator()?;
            for j in 0..sessions.GetCount()? {
                let session = sessions.GetSession(j)?;
                if session.GetState()? == AudioSessionStateActive {
                    pids.insert(session.cast::<IAudioSessionControl2>()?.GetProcessId()?);
                }
            }
        }
    }
    Ok(pids)
}

type Create = unsafe extern "system" fn(*mut HANDLE, u32, *const c_void, HANDLE, u64) -> i32;
type Export = unsafe extern "system" fn() -> isize;
type Change = unsafe extern "system" fn(HANDLE, HANDLE, i32, *const c_void, usize, u64) -> i32;

/// Freezes processes in a way that Windows undoes by itself when we close the handle, crash or get killed.
#[derive(Clone, Copy)]
pub struct Freezer {
    create: Create,
    change: Change,
}

impl Freezer {
    /// `None` before Windows 11, which cannot do this.
    pub fn new() -> Option<Self> {
        unsafe {
            let ntdll = GetModuleHandleW(w!("ntdll")).ok()?;
            Some(Self {
                create: std::mem::transmute::<Export, Create>(GetProcAddress(ntdll, s!("NtCreateProcessStateChange"))?),
                change: std::mem::transmute::<Export, Change>(GetProcAddress(ntdll, s!("NtChangeProcessState"))?),
            })
        }
    }

    /// Freezes one process and moves its memory out of RAM. Dropping the result wakes it.
    pub fn freeze(&self, pid: u32) -> Option<Owned> {
        const MAXIMUM_ALLOWED: u32 = 0x0200_0000;
        const SUSPEND: i32 = 0;
        let access =
            PROCESS_SUSPEND_RESUME | PROCESS_SET_INFORMATION | PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION;
        let process = open(pid, access).ok()?;
        let mut state = HANDLE::default();
        unsafe {
            if (self.create)(&mut state, MAXIMUM_ALLOWED, std::ptr::null(), process.0, 0) != 0 {
                return None;
            }
            let state = Owned(state);
            if (self.change)(state.0, process.0, SUSPEND, std::ptr::null(), 0, 0) != 0 {
                return None;
            }
            _ = K32EmptyWorkingSet(process.0);
            Some(state)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::time::Duration;

    /// A program without a window that keeps one processor core busy.
    fn busy() -> Child {
        Command::new("powershell")
            .args(["-NoProfile", "-Command", "while(1){}"])
            .stdout(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()
            .unwrap()
    }

    fn cpu_time(pid: u32) -> u64 {
        let p = open(pid, PROCESS_QUERY_LIMITED_INFORMATION).unwrap();
        let [mut a, mut b, mut kernel, mut user] = [FILETIME::default(); 4];
        unsafe { GetProcessTimes(p.0, &mut a, &mut b, &mut kernel, &mut user).unwrap() };
        (kernel.dwLowDateTime + user.dwLowDateTime) as u64
    }

    #[test]
    fn a_frozen_process_stops_and_runs_again_when_dropped() {
        let mut child = busy();
        let pid = child.id();
        let pause = || std::thread::sleep(Duration::from_millis(700));
        pause();
        let sleep = Freezer::new().expect("needs Windows 11").freeze(pid).expect("can freeze our own child");
        let a = cpu_time(pid);
        pause();
        let b = cpu_time(pid);
        drop(sleep);
        pause();
        let c = cpu_time(pid);
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(a, b, "it kept running while frozen");
        assert!(c > b, "it did not wake up");
    }

    #[test]
    fn windows_answers_our_questions() {
        let me = std::process::id();
        assert!(processes().unwrap().iter().any(|p| p.pid == me));
        assert!(started(me).is_some() && private_ram(me) > 0 && path(me).unwrap().ends_with(".exe"));
        assert!(!is_network_helper(me));
        let (free, total) = memory();
        assert!(free > 0 && free < total);
    }
}
