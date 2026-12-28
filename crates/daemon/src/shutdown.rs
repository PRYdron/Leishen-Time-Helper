use leishen_shared::paths::query_process_image_path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, OnceLock};
use std::thread;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::SetProcessShutdownParameters;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowThreadProcessId, PostMessageW, PostQuitMessage, RegisterClassW, TranslateMessage,
    CW_USEDEFAULT, EVENT_OBJECT_SHOW, EVENT_SYSTEM_FOREGROUND, MSG, OBJID_WINDOW,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_CLOSE, WM_ENDSESSION, WM_QUERYENDSESSION,
    WNDCLASSW, WS_OVERLAPPED,
};

const ENDSESSION_CLOSEAPP: usize = 0x0000_0001;
const ENDSESSION_LOGOFF: usize = 0x8000_0000;

#[allow(dead_code)]
pub enum WindowWakeSignal {
    LeishenWindowDetected(u32),
    ForegroundWindowChanged { pid: u32, exe_stem: String },
    SystemShutdownCommit,
}

struct HookGlobals {
    wake_tx: Sender<WindowWakeSignal>,
    shutdown_handler: Box<dyn Fn() + Send + Sync>,
    shutdown_sent: AtomicBool,
}

static HOOK_GLOBALS: OnceLock<HookGlobals> = OnceLock::new();

pub struct HiddenEventHost {
    hwnd: std::sync::Arc<std::sync::atomic::AtomicIsize>,
}

impl HiddenEventHost {
    pub fn start<F>(wake_tx: Sender<WindowWakeSignal>, on_shutdown: F) -> Self
    where
        F: Fn() + Send + Sync + 'static,
    {
        let _ = HOOK_GLOBALS.set(HookGlobals {
            wake_tx,
            shutdown_handler: Box::new(on_shutdown),
            shutdown_sent: AtomicBool::new(false),
        });

        let hwnd_slot = Arc::new(std::sync::atomic::AtomicIsize::new(0));
        let hwnd_clone = hwnd_slot.clone();

        let _ = thread::Builder::new()
            .name("win32-event-host".into())
            .spawn(move || unsafe {
                let _ = SetProcessShutdownParameters(0x320, 0);

                let hinst = GetModuleHandleW(None).unwrap_or_default();
                let cls_name: Vec<u16> = "LeishenHelperV4DaemonHost\0".encode_utf16().collect();
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(host_wnd_proc),
                    hInstance: hinst.into(),
                    lpszClassName: PCWSTR(cls_name.as_ptr()),
                    ..Default::default()
                };
                let _ = RegisterClassW(&wc);

                let title: Vec<u16> = "LeishenHelperV4Daemon\0".encode_utf16().collect();
                let hwnd = CreateWindowExW(
                    Default::default(),
                    PCWSTR(cls_name.as_ptr()),
                    PCWSTR(title.as_ptr()),
                    WS_OVERLAPPED,
                    CW_USEDEFAULT,
                    CW_USEDEFAULT,
                    0,
                    0,
                    None,
                    None,
                    hinst,
                    None,
                )
                .unwrap_or_default();

                hwnd_clone.store(hwnd.0 as isize, Ordering::SeqCst);

                let hook_fg = SetWinEventHook(
                    EVENT_SYSTEM_FOREGROUND,
                    EVENT_SYSTEM_FOREGROUND,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                );
                let hook_show = SetWinEventHook(
                    EVENT_OBJECT_SHOW,
                    EVENT_OBJECT_SHOW,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                );

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                if !hook_fg.is_invalid() {
                    let _ = UnhookWinEvent(hook_fg);
                }
                if !hook_show.is_invalid() {
                    let _ = UnhookWinEvent(hook_show);
                }
                if !hwnd.is_invalid() {
                    let _ = DestroyWindow(hwnd);
                }
            });

        Self { hwnd: hwnd_slot }
    }

    pub fn stop(&self) {
        let raw = self.hwnd.load(Ordering::SeqCst);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(HWND(raw as *mut _), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
    }
}

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_QUERYENDSESSION => {
            // Confirm we are ready to handle shutdown quickly in WM_ENDSESSION.
            LRESULT(1)
        }
        WM_ENDSESSION => {
            let ending = wparam.0 != 0;
            let flags = lparam.0 as usize;
            let is_real_shutdown =
                ending && (flags & (ENDSESSION_LOGOFF | ENDSESSION_CLOSEAPP)) == 0;
            if is_real_shutdown {
                if let Some(g) = HOOK_GLOBALS.get() {
                    if !g.shutdown_sent.swap(true, Ordering::SeqCst) {
                        (g.shutdown_handler)();
                        let _ = g.wake_tx.send(WindowWakeSignal::SystemShutdownCommit);
                    }
                }
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if hwnd.is_invalid() || id_object != OBJID_WINDOW.0 || id_child != 0 {
        return;
    }
    let Some(g) = HOOK_GLOBALS.get() else {
        return;
    };
    let mut pid = 0u32;
    let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid < 5 {
        return;
    }
    let Some(path) = query_process_image_path(pid) else {
        return;
    };
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return;
    };
    if stem.eq_ignore_ascii_case("leigod") || stem.eq_ignore_ascii_case("leigod_launcher") {
        let _ = g.wake_tx.send(WindowWakeSignal::LeishenWindowDetected(pid));
    } else if event == EVENT_SYSTEM_FOREGROUND {
        let _ = g.wake_tx.send(WindowWakeSignal::ForegroundWindowChanged {
            pid,
            exe_stem: stem.to_string(),
        });
    }
}
