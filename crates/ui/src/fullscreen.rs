use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use leishen_shared::protocol::ActiveGameView;
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId,
};

fn matches_game(pid:u32, own_pid:u32, games:&[ActiveGameView])->bool{
    pid!=0 && pid!=own_pid && games.iter().any(|g| !g.is_starting && g.matched_pid==Some(pid))
}

pub fn is_fullscreen_game_active(own_pid:u32,games:&[ActiveGameView])->bool{
    if !games.iter().any(|g|g.matched_pid.is_some()){return false}
    unsafe {
        let fg: HWND = GetForegroundWindow();
        if fg.is_invalid() {
            return false;
        }
        let mut fg_pid = 0u32;
        let _ = GetWindowThreadProcessId(fg, Some(&mut fg_pid));
        if !matches_game(fg_pid,own_pid,games) {
            return false;
        }

        let mut cls_buf = [0u16; 64];
        let len = GetClassNameW(fg, &mut cls_buf);
        if len > 0 {
            let cls = String::from_utf16_lossy(&cls_buf[..len as usize]);
            if matches!(
                cls.as_str(),
                "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
            ) {
                return false;
            }
        }

        let mut wr = RECT::default();
        if GetWindowRect(fg, &mut wr).is_err() {
            return false;
        }
        let mon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(mon, &mut mi).as_bool() {
            return false;
        }
        let mr = mi.rcMonitor;
        wr.left <= mr.left && wr.top <= mr.top && wr.right >= mr.right && wr.bottom >= mr.bottom
    }
}

#[test]
fn only_matched_game_can_switch_layout(){
    let mut snap=crate::demo_snapshot("playing");
    snap.active_games[0].matched_pid=Some(300);
    assert!(!matches_game(300,1,&[]));
    assert!(!matches_game(200,1,&snap.active_games));
    assert!(matches_game(300,1,&snap.active_games));
    snap.active_games[0].matched_pid=None;
    assert!(!matches_game(300,1,&snap.active_games));
}
