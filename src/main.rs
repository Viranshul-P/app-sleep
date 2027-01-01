#![windows_subsystem = "windows"]
//! The icon next to the clock, its menu, and the timer that drives the engine.

mod apps;
mod engine;
mod rules;
mod system;

use std::cell::RefCell;
use std::time::Duration;

use engine::{Engine, Options};
use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Console::{AttachConsole, GetStdHandle, ATTACH_PARENT_PROCESS, STD_OUTPUT_HANDLE};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const TRAY: u32 = WM_APP + 1;
const EVERY_MS: u32 = 5000;
const WAKE: usize = 1;
const PAUSE: usize = 2;
const QUIT: usize = 3;
const FIRST_APP: usize = 100;

thread_local! {
    static ENGINE: RefCell<Option<Engine>> = const { RefCell::new(None) };
    static WINDOW: RefCell<Option<HWND>> = const { RefCell::new(None) };
    static LAST_TIP: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Runs `f` on the engine. Does nothing when the engine is already busy, which Windows can cause by calling us again.
fn engine<T>(f: impl FnOnce(&mut Engine) -> T) -> Option<T> {
    ENGINE.with(|e| e.try_borrow_mut().ok()?.as_mut().map(f))
}

fn main() {
    unsafe {
        // Print to the terminal we were started from, unless the output already goes to a file.
        if GetStdHandle(STD_OUTPUT_HANDLE).is_ok_and(|h| h.is_invalid()) {
            _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
    let (options, status, test) = match read_arguments(std::env::args().skip(1)) {
        Ok(found) => found,
        Err(why) => {
            eprintln!("{why}\n\nUse: app-sleep [--status] [--unused SECONDS] [--always] [--only PROCESS_ID] [--test PROGRAM.EXE]");
            std::process::exit(2);
        }
    };
    if let Err(e) = run(options, status, test) {
        say(&format!("App Sleep had to stop: {}", e.message()));
        std::process::exit(1);
    }
}

/// The options, whether to print the status only, and a program to test right away.
type Arguments = (Options, bool, Option<String>);

fn read_arguments(mut args: impl Iterator<Item = String>) -> std::result::Result<Arguments, String> {
    let mut options = Options { unused: rules::UNUSED, always: false, only: None };
    let (mut status, mut test) = (false, None);
    while let Some(arg) = args.next() {
        if arg == "--test" {
            test = Some(args.next().ok_or("--test needs a program, such as Code.exe")?);
            continue;
        }
        let mut number = || args.next().and_then(|n| n.parse::<u32>().ok()).ok_or(format!("{arg} needs a number"));
        match arg.as_str() {
            "--status" => status = true,
            "--always" => options.always = true,
            "--unused" => options.unused = Duration::from_secs(number()?.into()),
            "--only" => options.only = Some(number()?),
            _ => return Err(format!("I do not know {arg}")),
        }
    }
    Ok((options, status, test))
}

fn run(options: Options, status: bool, test: Option<String>) -> Result<()> {
    unsafe {
        _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let Some(freezer) = system::Freezer::new() else {
            say("App Sleep needs Windows 11.");
            return Ok(());
        };
        let testing = options.only.is_some();
        let mut e = Engine::new(apps::load(), freezer, options);
        if status {
            e.look()?;
            println!("{}", e.lines().join("\n"));
            return Ok(());
        }
        // A test that touches one app only may run next to the real thing.
        let _one = CreateMutexW(None, false, w!("Local\\AppSleep"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS && !testing {
            say("App Sleep is already running. Look for the moon next to the clock.");
            return Ok(());
        }
        ENGINE.with(|slot| *slot.borrow_mut() = Some(e));

        let instance = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(window),
            hInstance: instance,
            lpszClassName: w!("AppSleep"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            Default::default(),
            class.lpszClassName,
            w!("App Sleep"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )?;
        WINDOW.with(|w| *w.borrow_mut() = Some(hwnd));
        add_icon(hwnd);
        // Restoring a minimized window and switching to a window both end in one of these two.
        for event in [EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND] {
            _ = SetWinEventHook(event, event, None, Some(switched), 0, 0, WINEVENT_OUTOFCONTEXT);
        }
        SetTimer(Some(hwnd), 1, EVERY_MS, None);
        match test {
            Some(program) => {
                println!("{}", engine(|e| e.try_app(&program)).unwrap_or_default());
                update_tip(hwnd);
            }
            None => {
                _ = engine(Engine::tick);
                update_tip(hwnd);
            }
        }
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        engine(Engine::wake_all);
        _ = Shell_NotifyIconW(NIM_DELETE, &icon(hwnd));
    }
    Ok(())
}

unsafe extern "system" fn switched(_: HWINEVENTHOOK, _: u32, w: HWND, _: i32, _: i32, _: u32, _: u32) {
    engine(|e| e.wake_owner_of_window(system::owner(w)));
    WINDOW.with(|win| {
        if let Some(hwnd) = *win.borrow() {
            update_tip(hwnd);
        }
    });
}

unsafe extern "system" fn window(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_TIMER => {
            engine(Engine::tick);
            update_tip(hwnd);
        }
        TRAY if matches!(lparam.0 as u32, WM_RBUTTONUP | WM_LBUTTONUP) => show_menu(hwnd),
        WM_ENDSESSION if wparam.0 != 0 => {
            engine(Engine::wake_all);
        }
        WM_DESTROY => PostQuitMessage(0),
        // Explorer restarted and forgot every icon.
        m if m == RegisterWindowMessageW(w!("TaskbarCreated")) => add_icon(hwnd),
        _ => return DefWindowProcW(hwnd, message, wparam, lparam),
    }
    LRESULT(0)
}

fn icon(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, ..Default::default() }
}

fn put(text: &str, field: &mut [u16]) {
    let end = field.len() - 1;
    for (to, from) in field[..end].iter_mut().zip(text.encode_utf16()) {
        *to = from;
    }
}

fn add_icon(hwnd: HWND) {
    let mut i = icon(hwnd);
    i.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    i.uCallbackMessage = TRAY;
    put("App Sleep", &mut i.szTip);
    unsafe {
        let moon = include_bytes!("../icons/moon.png");
        i.hIcon = CreateIconFromResourceEx(moon, true, 0x30000, 32, 32, LR_DEFAULTCOLOR).unwrap_or_default();
        _ = Shell_NotifyIconW(NIM_ADD, &i);
    }
    // Explorer may have restarted and forgotten the tooltip; force a refresh.
    LAST_TIP.with(|last| *last.borrow_mut() = None);
    update_tip(hwnd);
}

fn notify(hwnd: HWND, text: &str) {
    let mut i = icon(hwnd);
    i.uFlags = NIF_INFO;
    put("App Sleep", &mut i.szInfoTitle);
    put(text, &mut i.szInfo);
    unsafe { _ = Shell_NotifyIconW(NIM_MODIFY, &i) };
}

/// What the moon's hover text should say for this many asleep apps.
fn asleep_tip(count: usize) -> String {
    match count {
        0 => "App Sleep".into(),
        1 => "1 app asleep".into(),
        n => format!("{n} apps asleep"),
    }
}

/// Sets the hover text to say how many apps are asleep, only when it changes.
/// Leaves the old text alone when the engine is busy and can't tell right now.
fn update_tip(hwnd: HWND) {
    let Some(count) = engine(|e| e.asleep()) else { return };
    let tip = asleep_tip(count);
    LAST_TIP.with(|last| {
        if last.borrow().as_deref() == Some(tip.as_str()) {
            return;
        }
        *last.borrow_mut() = Some(tip.clone());
    });
    let mut i = icon(hwnd);
    i.uFlags = NIF_TIP;
    put(&tip, &mut i.szTip);
    unsafe { _ = Shell_NotifyIconW(NIM_MODIFY, &i) };
}

fn say(text: &str) {
    eprintln!("{text}");
    unsafe { MessageBoxW(None, &HSTRING::from(text), w!("App Sleep"), MB_OK | MB_ICONINFORMATION) };
}

unsafe fn show_menu(hwnd: HWND) {
    let Some((lines, programs, paused)) = engine(|e| {
        _ = e.look();
        (e.lines(), e.can_try(), e.paused)
    }) else {
        return;
    };
    update_tip(hwnd);
    let (Ok(menu), Ok(tests)) = (CreatePopupMenu(), CreatePopupMenu()) else { return };
    // "&" would underline the next letter.
    let add = |to: HMENU, flags: MENU_ITEM_FLAGS, id: usize, text: &str| {
        _ = AppendMenuW(to, flags, id, &HSTRING::from(text.replace('&', "&&")));
    };
    let (free, total) = system::memory();
    let gb = |bytes: u64| bytes as f64 / (1u64 << 30) as f64;
    add(menu, MF_GRAYED, 0, &format!("Free memory: {:.1} of {:.1} GB", gb(free), gb(total)));
    for line in if lines.is_empty() { vec!["None of the apps I know are open".into()] } else { lines } {
        add(menu, MF_GRAYED, 0, &line);
    }
    _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    add(menu, MF_STRING, WAKE, "Wake everything");
    add(menu, if paused { MF_CHECKED } else { MF_STRING }, PAUSE, "Pause");
    for (n, program) in programs.iter().enumerate() {
        add(tests, MF_STRING, FIRST_APP + n, program);
    }
    add(menu, MF_POPUP, tests.0 as usize, "Test an app for 1 minute");
    _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    add(menu, MF_STRING, QUIT, "Quit");

    let mut at = POINT::default();
    _ = GetCursorPos(&mut at);
    // Without this the menu stays open when you click elsewhere.
    _ = SetForegroundWindow(hwnd);
    let picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY, at.x, at.y, None, hwnd, None).0 as usize;
    _ = DestroyMenu(menu);
    match picked {
        WAKE => _ = engine(Engine::wake_all),
        PAUSE => {
            engine(|e| {
                e.paused = !e.paused;
                if e.paused {
                    e.wake_all();
                }
            });
        }
        QUIT => _ = DestroyWindow(hwnd),
        n if n >= FIRST_APP => {
            if let Some(text) = engine(|e| e.try_app(&programs[n - FIRST_APP])) {
                notify(hwnd, &text);
            }
        }
        _ => {}
    }
    update_tip(hwnd);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_read() {
        let read = |line: &str| read_arguments(line.split_whitespace().map(String::from));
        let (o, status, test) = read("--status --unused 5 --always --only 42 --test Code.exe").unwrap();
        assert!(status && o.always && o.only == Some(42) && o.unused == Duration::from_secs(5));
        assert_eq!(test.as_deref(), Some("Code.exe"));
        assert!(read("--unused").is_err());
        assert!(read("--test").is_err());
        assert!(read("--nonsense").is_err());
    }

    #[test]
    fn asleep_tip_words() {
        assert_eq!(asleep_tip(0), "App Sleep");
        assert_eq!(asleep_tip(1), "1 app asleep");
        assert_eq!(asleep_tip(2), "2 apps asleep");
        assert_eq!(asleep_tip(10), "10 apps asleep");
    }
}
