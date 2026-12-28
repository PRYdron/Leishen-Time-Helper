use crate::d2d::{
    accent_color, apply_dwm_chrome, brush, draw_button, draw_cover_fill, draw_esports_bolt,
    draw_text, draw_text_ex, draw_toggle_switch, fill_circle, fill_round_rect, hit_rect,
    linear_gradient, rect_f, rgba, stroke_round_rect, D2dSurface,
};
use leishen_shared::config::FullscreenBehavior;

use leishen_shared::protocol::{CountdownReason, StateSnapshot, UiCommand};
use std::collections::HashMap;
use std::time::Instant;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, InvalidateRect, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GetCursorPos, GetWindowRect, LoadCursorW, RegisterClassW,
    SetLayeredWindowAttributes, SetWindowPos, ShowWindow, HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW,
    LWA_ALPHA, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE,
    WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OverlayControlId {
    BtnSettings,
    BtnCollapse,
    BtnHide, BtnClose,
    ToggleAutoPause,
    BtnPauseNow,
    BtnExtend5m,
    BtnSkip,
    BtnOpenLeishen,
}

#[allow(dead_code)]
pub enum OverlayAction {
    Command(UiCommand),
    OpenSettings,
    HideToTray, AskExit,
    SavePosition(i32, i32),
    ToggleCollapsed(bool),
}

pub struct OverlayWindow {
    pub hwnd: HWND,
    pub d2d: D2dSurface,
    pub visible: bool,
    pub hover_expanded: bool,
    pub mouse_inside: bool,
    pub leave_at: Option<Instant>,
    pub fullscreen_active: bool,
    pub dragging: bool,
    pub drag_origin_cursor: POINT,
    pub drag_origin_win: POINT,
    pub hovered_ctrl: Option<OverlayControlId>,
    pub hit_boxes: HashMap<OverlayControlId, D2D_RECT_F>,
    pub pulse_phase: f32,
    pub dpi: f32,
    pub cur_w_dip: f32,
    pub cur_h_dip: f32,
}

impl OverlayWindow {
    pub fn create(wnd_proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> windows::Win32::Foundation::LRESULT) -> Result<Self, String> {
        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let cls: Vec<u16> = "LeishenHelperV4Overlay\0".encode_utf16().collect();
        let title: Vec<u16> = "雷神时长助手\0".encode_utf16().collect();

        unsafe {
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinst.into(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: PCWSTR(cls.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
                PCWSTR(cls.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP,
                120,
                80,
                404,
                226,
                None,
                None,
                hinst,
                None,
            )
            .map_err(|e| format!("创建悬浮窗失败: {}", e))?;

            let dpi = (GetDpiForWindow(hwnd).max(96)) as f32;
            apply_dwm_chrome(hwnd, Some(0x283652));
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 240, LWA_ALPHA);

            let d2d = D2dSurface::new()?;
            Ok(Self {
                hwnd,
                d2d,
                visible: true,
                hover_expanded: false,
                mouse_inside: false,
                leave_at: None,
                fullscreen_active: false,
                dragging: false,
                drag_origin_cursor: POINT::default(),
                drag_origin_win: POINT::default(),
                hovered_ctrl: None,
                hit_boxes: HashMap::new(),
                pulse_phase: 0.0,
                dpi,
                cur_w_dip: 392.0,
                cur_h_dip: 206.0,
            })
        }
    }

    pub fn dpi_scale(&self) -> f32 {
        self.dpi / 96.0
    }

    pub fn is_effectively_collapsed(&self, snap: &StateSnapshot) -> bool {
        if self.fullscreen_active
            && snap.config.overlay.fullscreen_behavior == FullscreenBehavior::LowDistraction
        {
            return true;
        }
        snap.config.overlay.collapsed && !self.hover_expanded
    }

    pub fn sync_window_metrics(&mut self, snap: &StateSnapshot, init_position: bool) {
        unsafe {
            self.dpi = (GetDpiForWindow(self.hwnd).max(96)) as f32;
        }
        let scale = self.dpi_scale();

        let hide_for_fs = self.fullscreen_active
            && snap.config.overlay.fullscreen_behavior == FullscreenBehavior::AutoHide;
        let low_distraction = self.fullscreen_active
            && snap.config.overlay.fullscreen_behavior == FullscreenBehavior::LowDistraction;

        let collapsed = self.is_effectively_collapsed(snap);
        let (w_dip, h_dip) = if low_distraction {
            (278.0, 42.0)
        } else if collapsed {
            (392.0, 48.0)

        } else {
            (392.0, 206.0)
        };

        let size_changed = (self.cur_w_dip - w_dip).abs() > 0.5 || (self.cur_h_dip - h_dip).abs() > 0.5;
        self.cur_w_dip = w_dip;
        self.cur_h_dip = h_dip;

        let w_px = (w_dip * scale).round() as i32;
        let h_px = (h_dip * scale).round() as i32;

        unsafe {
            let z = if snap.config.overlay.always_on_top {
                HWND_TOPMOST
            } else {
                HWND_NOTOPMOST
            };

            if init_position {
                let (x, y) = if let (Some(px), Some(py)) =
                    (snap.config.overlay.pos_x, snap.config.overlay.pos_y)
                {
                    (px, py)
                } else {
                    let mon = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST);
                    let mut mi = MONITORINFO {
                        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    let _ = GetMonitorInfoW(mon, &mut mi);
                    (mi.rcWork.right - w_px - 22, mi.rcWork.top + 56)
                };
                let (x,y)=if crate::offscreen_preview(){(-24000,-24000)}else{(x,y)};
                let _ = SetWindowPos(self.hwnd, z, x, y, w_px, h_px, SWP_NOACTIVATE);
                if !crate::offscreen_preview(){self.clamp_to_monitor(snap.config.overlay.edge_snap);}
            } else if size_changed {
                let _ = SetWindowPos(self.hwnd, z, 0, 0, w_px, h_px, SWP_NOMOVE | SWP_NOACTIVATE);
                self.d2d.resize(w_px as u32, h_px as u32);
                if !crate::offscreen_preview(){self.clamp_to_monitor(snap.config.overlay.edge_snap);}
            } else {
                let _ = SetWindowPos(self.hwnd, z, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }

            let op_pct = if low_distraction {
                snap.config.overlay.opacity_percent.min(62)
            } else {
                snap.config.overlay.opacity_percent
            };
            let alpha = ((op_pct as f32 / 100.0) * 255.0).round().clamp(110.0, 255.0) as u8;
            let _ = SetLayeredWindowAttributes(self.hwnd, COLORREF(0), alpha, LWA_ALPHA);

            let border_hex = match snap.accent_kind.as_str() {
                "volt" => 0x263044,
                "amber" => 0x996515,
                "danger" => 0x99263C,
                _ => 0x263044,
            };
            apply_dwm_chrome(self.hwnd, Some(border_hex));

            if self.visible && !hide_for_fs {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            } else {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }

    pub fn clamp_to_monitor(&self, edge_snap: bool) -> (i32, i32) {
        unsafe {
            let mut wr = RECT::default();
            let _ = GetWindowRect(self.hwnd, &mut wr);
            let w = wr.right - wr.left;
            let h = wr.bottom - wr.top;
            let mon = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(mon, &mut mi).as_bool() {
                return (wr.left, wr.top);
            }
            let work = mi.rcWork;
            let mut x = wr.left.clamp(work.left, (work.right - w).max(work.left));
            let mut y = wr.top.clamp(work.top, (work.bottom - h).max(work.top));
            if edge_snap {
                const SNAP: i32 = 18;
                if (x - work.left).abs() <= SNAP {
                    x = work.left + 8;
                } else if (work.right - (x + w)).abs() <= SNAP {
                    x = work.right - w - 8;
                }
                if (y - work.top).abs() <= SNAP {
                    y = work.top + 8;
                } else if (work.bottom - (y + h)).abs() <= SNAP {
                    y = work.bottom - h - 8;
                }
            }
            if x != wr.left || y != wr.top {
                let _ = SetWindowPos(
                    self.hwnd,
                    HWND::default(),
                    x,
                    y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            (x, y)
        }
    }

    pub fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }

    pub fn begin_drag(&mut self) {
        unsafe {
            let mut cur = POINT::default();
            let _ = GetCursorPos(&mut cur);
            let mut wr = RECT::default();
            let _ = GetWindowRect(self.hwnd, &mut wr);
            self.dragging = true;
            self.drag_origin_cursor = cur;
            self.drag_origin_win = POINT {
                x: wr.left,
                y: wr.top,
            };
            let _ = SetCapture(self.hwnd);
        }
    }

    pub fn update_drag(&self) {
        if !self.dragging {
            return;
        }
        unsafe {
            let mut cur = POINT::default();
            let _ = GetCursorPos(&mut cur);
            let nx = self.drag_origin_win.x + (cur.x - self.drag_origin_cursor.x);
            let ny = self.drag_origin_win.y + (cur.y - self.drag_origin_cursor.y);
            let _ = SetWindowPos(
                self.hwnd,
                HWND::default(),
                nx,
                ny,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    pub fn end_drag(&mut self, edge_snap: bool) -> Option<(i32, i32)> {
        if !self.dragging {
            return None;
        }
        self.dragging = false;
        unsafe {
            let _ = ReleaseCapture();
        }
        Some(self.clamp_to_monitor(edge_snap))
    }

    pub fn on_mouse_move(&mut self, px_x: i32, px_y: i32, snap: &StateSnapshot) -> bool {
        if self.dragging {
            self.update_drag();
            return false;
        }
        if !self.mouse_inside {
            self.mouse_inside = true;
            self.leave_at = None;
            unsafe {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: self.hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
            }
            if snap.config.overlay.collapsed
                && snap.config.overlay.hover_expand_when_collapsed
                && !self.hover_expanded
            {
                self.hover_expanded = true;
                self.sync_window_metrics(snap, false);
                self.invalidate();
                return true;
            }
        }
        let scale = self.dpi_scale();
        let x = px_x as f32 / scale;
        let y = px_y as f32 / scale;
        let prev = self.hovered_ctrl;
        self.hovered_ctrl = self
            .hit_boxes
            .iter()
            .find(|(_, r)| hit_rect(**r, x, y))
            .map(|(id, _)| *id);
        if prev != self.hovered_ctrl {
            self.invalidate();
            return true;
        }
        false
    }

    pub fn on_mouse_leave(&mut self) {
        self.mouse_inside = false;
        self.hovered_ctrl = None;
        if self.hover_expanded {
            self.leave_at = Some(Instant::now());
        }
        self.invalidate();
    }

    pub fn on_left_click(&mut self, px_x: i32, px_y: i32, snap: &StateSnapshot) -> Option<OverlayAction> {
        let scale = self.dpi_scale();
        let x = px_x as f32 / scale;
        let y = px_y as f32 / scale;
        let hit = self
            .hit_boxes
            .iter()
            .find(|(_, r)| hit_rect(**r, x, y))
            .map(|(id, _)| *id);

        match hit {
            Some(OverlayControlId::BtnSettings) => Some(OverlayAction::OpenSettings),
            Some(OverlayControlId::BtnCollapse) => {
                let next = !snap.config.overlay.collapsed;
                self.hover_expanded = false;
                Some(OverlayAction::ToggleCollapsed(next))
            }
            Some(OverlayControlId::BtnClose) => Some(OverlayAction::AskExit),
            Some(OverlayControlId::BtnHide) => Some(OverlayAction::HideToTray),
            Some(OverlayControlId::ToggleAutoPause) => Some(OverlayAction::Command(
                UiCommand::SetAutoPause {
                    enabled: !snap.auto_pause_enabled,
                },
            )),
            Some(OverlayControlId::BtnPauseNow) => Some(OverlayAction::Command(UiCommand::PauseNow)),
            Some(OverlayControlId::BtnExtend5m) => Some(OverlayAction::Command(
                UiCommand::ExtendCountdown { seconds: 300 },
            )),
            Some(OverlayControlId::BtnSkip) => Some(OverlayAction::Command(UiCommand::SkipRound)),
            Some(OverlayControlId::BtnOpenLeishen) => {
                Some(OverlayAction::Command(UiCommand::OpenLeishen))
            }
            None => {
                self.begin_drag();
                None
            }
        }
    }

    pub fn paint(&mut self, snap: &StateSnapshot) {
        let hwnd = self.hwnd;
        let scale = self.dpi_scale();
        let w = self.cur_w_dip;
        let h = self.cur_h_dip;

        let cover_path=current_cover(snap);

        if self.d2d.ensure_target(hwnd).is_err() {
            return;
        }
        let cover_bmp = cover_path.as_deref().and_then(|p| self.d2d.load_bitmap(p));
        let Some(rt) = self.d2d.rt.clone() else {
            return;
        };

        self.hit_boxes.clear();

        unsafe {
            rt.BeginDraw();
            let xf = Matrix3x2 {
                M11: scale,
                M12: 0.0,
                M21: 0.0,
                M22: scale,
                M31: 0.0,
                M32: 0.0,
            };
            rt.SetTransform(&xf);
            rt.Clear(Some(&rgba(0x090D16, 1.0)));
        }

        let accent = accent_color(&snap.accent_kind);
        let collapsed = self.is_effectively_collapsed(snap);
        let low_distraction = self.fullscreen_active
            && snap.config.overlay.fullscreen_behavior == FullscreenBehavior::LowDistraction;

        if low_distraction {
            self.paint_low_distraction(&rt, snap, w, h, accent);
        } else if collapsed {
            self.paint_mini_pill(&rt, snap, w, h, accent);
        } else {
            self.paint_expanded(&rt, snap, w, h, accent, cover_bmp.as_ref());
        }

        let end_res = unsafe { rt.EndDraw(None, None) };
        if end_res.is_err() {
            self.d2d.discard_target();
        }
    }

    fn paint_low_distraction(
        &mut self,
        rt: &windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget,
        snap: &StateSnapshot,
        w: f32,
        h: f32,
        accent: windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F,
    ) {
        fill_round_rect(rt, rect_f(0.0, 0.0, w, h), 10.0, rgba(0x0A0F1A, 0.94));
        stroke_round_rect(rt, rect_f(0.5, 0.5, w - 1.0, h - 1.0), 10.0, rgba(0x38BDF8, 0.35), 1.0);
        fill_circle(rt, 16.0, h * 0.5, 4.0, accent);
        let text = if let Some(cd) = &snap.countdown {
            format!(
                "{:02}:{:02} · {} · 低干扰",
                cd.remaining_seconds / 60,
                cd.remaining_seconds % 60,
                snap.status_tag
            )
        } else {
            format!("{} · {}", snap.status_tag, snap.status_headline)
        };
        draw_text(
            rt,
            &self.d2d,
            &text,
            rect_f(28.0, 0.0, w - 36.0, h),
            12.0,
            true,
            rgba(0xE2E8F0, 0.95),
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        );
    }

    fn paint_mini_pill(
        &mut self,
        rt: &windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget,
        snap: &StateSnapshot,
        w: f32,
        h: f32,
        accent: windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F,
    ) {
        fill_round_rect(rt, rect_f(0.0, 0.0, w, h), 12.0, rgba(0x0B101C, 1.0));
        stroke_round_rect(rt, rect_f(0.5, 0.5, w - 1.0, h - 1.0), 12.0, accent, 1.0);

        draw_esports_bolt(rt, 13.0, 14.0, 0.92, accent);
        let pulse = 0.25 + 0.25 * (self.pulse_phase.sin() * 0.5 + 0.5);
        fill_circle(rt, 38.0, h * 0.5, 6.5, windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F { a: pulse, ..accent });
        fill_circle(rt, 38.0, h * 0.5, 3.2, accent);

        let left_x = 50.0;
        if let Some(cd) = &snap.countdown {
            let t = format!("{:02}:{:02}", cd.remaining_seconds / 60, cd.remaining_seconds % 60);
            draw_text_ex(
                rt,
                &self.d2d,
                "Bahnschrift",
                &t,
                rect_f(left_x, 0.0, 62.0, h),
                19.0,
                DWRITE_FONT_WEIGHT_BOLD,
                true,
                accent,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            );
            draw_text(
                rt,
                &self.d2d,
                &format!("{} · {}", snap.status_tag, snap.status_headline),
                rect_f(left_x + 64.0, 0.0, 185.0, h),
                12.5,
                false,
                rgba(0xCBD5E1, 1.0),
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            );
        } else {
            draw_text(
                rt,
                &self.d2d,
                &format!("{}  ·  {}", snap.status_tag, snap.status_headline),
                rect_f(left_x, 0.0, 248.0, h),
                13.0,
                true,
                rgba(0xF1F5F9, 1.0),
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            );
        }

        let btn_set = rect_f(w - 68.0, 9.0, 28.0, 30.0);
        let btn_exp = rect_f(w - 36.0, 9.0, 28.0, 30.0);
        self.hit_boxes.insert(OverlayControlId::BtnSettings, btn_set);
        self.hit_boxes.insert(OverlayControlId::BtnCollapse, btn_exp);

        draw_button(
            rt,
            &self.d2d,
            btn_set,
            "⚙",
            rgba(0xFFFFFF, 0.06),
            None,
            rgba(0xCBD5E1, 1.0),
            self.hovered_ctrl == Some(OverlayControlId::BtnSettings),
            13.0,
            false,
        );
        draw_button(
            rt,
            &self.d2d,
            btn_exp,
            "▾",
            rgba(0xFFFFFF, 0.06),
            None,
            accent,
            self.hovered_ctrl == Some(OverlayControlId::BtnCollapse),
            14.0,
            true,
        );
    }

    fn paint_expanded(
        &mut self,
        rt: &windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget,
        snap: &StateSnapshot,
        w: f32,
        h: f32,
        accent: windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F,
        cover_bmp: Option<&windows::Win32::Graphics::Direct2D::ID2D1Bitmap>,
    ) {
        // 1. Base background + cover artwork with dark esports mask
        fill_round_rect(rt, rect_f(0.0, 0.0, w, h), 14.0, rgba(0x0A0F1A, 1.0));
        if let Some(bmp) = cover_bmp {
            let size = unsafe { bmp.GetSize() };
            let dst = if size.height > size.width {
                rect_f(w-266.0,h-394.0,266.0,399.0)
            } else {rect_f(75.0,0.0,w-75.0,h)};
            draw_cover_fill(rt,bmp,dst,1.0);
        } else {
            // Subtle esports cyber diagonal glow when no local game cover exists
            if let Some(g) = linear_gradient(
                rt,
                (w * 0.45, 0.0),
                (w, h),
                &[
                    (0.0, rgba(0x153964, 0.24)),
                    (0.6, rgba(0x257ABD, 0.66)),
                    (1.0, rgba(0x80DC7B, 0.48)),
                ],
            ) {
                unsafe {
                    rt.FillRectangle(&rect_f(0.0, 0.0, w, h), &g);
                }
            }
        }

        // Left-to-right readability gradient mask
        if let Some(mask_lr) = linear_gradient(
            rt,
            (0.0, 0.0),
            (w, 0.0),
            &[
                (0.0, rgba(0x090D16, 0.98)),
                (0.36, rgba(0x0A0F1B, 0.96)),
                (0.72, rgba(0x0C1322, 0.42)),
                (1.0, rgba(0x0A0F1A, 0.14)),
            ],
        ) {
            unsafe {
                rt.FillRectangle(&rect_f(0.0, 0.0, w, h), &mask_lr);
            }
        }
        // Bottom vignette for action footer clarity
        if let Some(mask_tb) = linear_gradient(
            rt,
            (0.0, 0.0),
            (0.0, h),
            &[
                (0.0, rgba(0x070B12, 0.65)),
                (0.32, rgba(0x090D16, 0.0)),
                (0.72, rgba(0x090D16, 0.67)),
                (1.0, rgba(0x080C15, 0.98)),
            ],
        ) {
            unsafe {
                rt.FillRectangle(&rect_f(0.0, 0.0, w, h), &mask_tb);
            }
        }


        // 2. Top Brand Bar
        draw_esports_bolt(rt, 16.0, 12.0, 0.92, rgba(0xC0FC49, 1.0));
        draw_text(
            rt,
            &self.d2d,
            "雷神时长助手",
            rect_f(48.0, 11.0, 118.0, 24.0),
            13.5,
            true,
            rgba(0xF8FAFC, 1.0),
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        );
        for (i,(id,glyph)) in [
            (OverlayControlId::BtnSettings,"\u{E713}"),
            (OverlayControlId::BtnCollapse,"\u{E70E}"),
            (OverlayControlId::BtnHide,"\u{E921}"),
            (OverlayControlId::BtnClose,"\u{E8BB}"),
        ].into_iter().enumerate(){
            let r=rect_f(w-129.0+i as f32*30.0,9.0,29.0,29.0);
            self.hit_boxes.insert(id,r);
            if self.hovered_ctrl==Some(id){fill_round_rect(rt,r,7.0,rgba(if i==3 {0xE34D63}else{0xFFFFFF},if i==3 {0.8}else{0.16}));}
            draw_text_ex(rt,&self.d2d,"Segoe MDL2 Assets",glyph,r,if i==0 {18.0}else{14.0},DWRITE_FONT_WEIGHT_NORMAL,false,rgba(0xF8FAFC,1.0),DWRITE_TEXT_ALIGNMENT_CENTER,DWRITE_PARAGRAPH_ALIGNMENT_CENTER,false);
        }
        let idle = snap.active_games.is_empty() && matches!(snap.status_tag.as_str(),"实时监控中"|"待机监听中");
        let tag=if idle {"监控中"}else{&snap.status_tag};
        let accent=if idle {rgba(0xC0FC49,1.0)}else{accent};
        // 3. Status Chip + Game Name + Platform Tag
        let pulse = 0.22 + 0.30 * (self.pulse_phase.sin() * 0.5 + 0.5);
        fill_circle(
            rt,
            24.0,
            58.0,
            7.0,
            windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F { a: pulse, ..accent },
        );
        fill_circle(rt, 24.0, 58.0, 3.4, accent);

        draw_text(
            rt,
            &self.d2d,
            tag,
            rect_f(36.0,47.0,158.0,22.0),
            12.5,
            true,
            accent,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        );

        let divider=46.0+tag.chars().count() as f32*13.0;
        fill_round_rect(rt,rect_f(divider,52.0,1.0,12.0),0.5,rgba(0xFFFFFF,0.42));
        let right_label = match snap.active_games.first(){
            Some(g) if snap.countdown.is_some()=>g.game_name.clone(),
            Some(g) if !g.platform.is_empty()=>g.platform.clone(),
            _=>"雷神加速器".to_owned(),
        };
        draw_text(
            rt,
            &self.d2d,
            &right_label,
            rect_f(divider+10.0,47.0,w-divider-26.0,22.0),
            12.0,
            false,
            rgba(0xCBD5E1, 0.95),
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        );

        // 4. Hero Countdown OR Game Headline
        if let Some(cd) = &snap.countdown {
            let t = format!("{:02}:{:02}", cd.remaining_seconds / 60, cd.remaining_seconds % 60);
            draw_text_ex(
                rt,
                &self.d2d,
                "Bahnschrift",
                &t,
                rect_f(16.0, 65.0, 210.0, 58.0),
                50.0,
                DWRITE_FONT_WEIGHT_BOLD,
                true,
                accent,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            );
            // Retry badge if retrying
            if cd.reason == CountdownReason::RetryPause {
                let badge = format!("重试 {}/{}", cd.retry_attempt, cd.max_retries);
                fill_round_rect(rt, rect_f(176.0, 82.0, 74.0, 22.0), 6.0, rgba(0xFFB020, 0.2));
                draw_text(
                    rt,
                    &self.d2d,
                    &badge,
                    rect_f(176.0, 82.0, 74.0, 22.0),
                    11.0,
                    true,
                    rgba(0xFFB020, 1.0),
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                );
            }
        } else {
            let headline=if idle {"等待加速"}else if snap.verification.server_paused_but_local_active {"本机仍在加速"}else{&snap.status_headline};
            let hero_size=(348.0/headline.chars().count().max(1) as f32).clamp(16.0,30.0);
            draw_text_ex(
                rt,
                &self.d2d,
                "Microsoft YaHei UI",
                headline,
                rect_f(17.0,72.0,w-34.0,48.0),
                hero_size,
                DWRITE_FONT_WEIGHT_BOLD,
                false,
                if snap.verification.server_paused_but_local_active {
                    rgba(0xFFB020, 1.0)
                } else {
                    rgba(0xFFFFFF, 1.0)
                },
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            );
        }

        // 5. Detail Subtitle + Remaining Member Time Pill
        let detail_y = 128.0;
        draw_text(
            rt,
            &self.d2d,
            if idle {"开始加速后将自动识别游戏"}
            else if snap.verification.server_paused_but_local_active {"账号已停计，请在雷神手动断开"}
            else if snap.status_tag=="游戏运行中" && snap.auto_pause_enabled && snap.config.rules.exit_wait_enabled {"游戏退出后将按设置自动暂停"}
            else if snap.status_tag=="账号已停计" {"已复核剩余时长"}
            else if snap.status_tag=="加速中 · 未识别进程" {"在设置中指定游戏进程"}
            else {&snap.status_detail},
            rect_f(18.0, detail_y, if idle || snap.verification.remaining_seconds.is_none(){w-36.0}else{w-148.0},20.0),
            12.0,
            false,
            rgba(0xCBD5E1, 0.92),
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        );

        if !idle && snap.verification.remaining_seconds.is_some(){ let bal=format!("剩余 {}",snap.verification.balance_text);
        draw_text(
            rt,
            &self.d2d,
            &bal,
            rect_f(w - 134.0, detail_y, 118.0, 20.0),
            11.5,
            true,
            rgba(0xF4F7FA,1.0),
            DWRITE_TEXT_ALIGNMENT_TRAILING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        ); }

        let bar_y=154.0;
        // 7. Animated Gradient Progress Bar
        let track = rect_f(18.0, bar_y, w - 36.0, 4.0);
        fill_round_rect(rt, track, 2.0, rgba(0xD4E99D, 0.32));
        let ratio = if let Some(cd) = &snap.countdown {
            (cd.remaining_seconds as f32 / cd.total_seconds.max(1) as f32).clamp(0.0, 1.0)
        } else if snap.active_games.iter().any(|g| !g.is_free) {
            1.0
        } else {
            0.0
        };
        let fill_w = ((w - 36.0) * ratio).max(4.0);
        let fill_r = rect_f(18.0, bar_y, fill_w, 4.0);
        if ratio>0.0 { if let Some(pg) = linear_gradient(
            rt,
            (18.0, bar_y),
            (18.0 + fill_w, bar_y),
            &[(0.0, rgba(0xC0FC49, 1.0)), (1.0, accent)],
        ) {
            unsafe {
                let rr = windows::Win32::Graphics::Direct2D::D2D1_ROUNDED_RECT {
                    rect: fill_r,
                    radiusX: 2.0,
                    radiusY: 2.0,
                };
                rt.FillRoundedRectangle(&rr, &pg);
            }
        }}

        // 8. Bottom Action Footer (Auto-pause Switch + Quick Controls)
        let foot_y = h - 44.0;
        let sw_rect = draw_toggle_switch(
            rt,
            18.0,
            foot_y + 7.0,
            snap.auto_pause_enabled,
            !snap.is_verifying,
        );
        self.hit_boxes.insert(
            OverlayControlId::ToggleAutoPause,
            rect_f(sw_rect.left, foot_y + 2.0, 102.0, 32.0),
        );
        draw_text(
            rt,
            &self.d2d,
            "自动暂停",
            rect_f(63.0, foot_y + 4.0, 62.0, 26.0),
            12.0,
            false,
            rgba(0xDCE3EE, 1.0),
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        );

        let mut rx = w - 18.0;
        if !idle && snap.has_session_token && !snap.is_verifying && !snap.verification.server_paused_but_local_active {
            // Primary CTA: 立即暂停
            let r_pause = rect_f(rx - 82.0, foot_y + 3.0, 82.0, 30.0);
            self.hit_boxes.insert(OverlayControlId::BtnPauseNow, r_pause);
            draw_button(
                rt,
                &self.d2d,
                r_pause,
                "立即暂停",
                rgba(0xC0FC49, 1.0),
                None,
                rgba(0x0A110C, 1.0),
                self.hovered_ctrl == Some(OverlayControlId::BtnPauseNow),
                12.0,
                true,
            );
            rx -= 88.0;

            // Skip button
            let r_skip = rect_f(rx - 54.0, foot_y + 3.0, 54.0, 30.0);
            self.hit_boxes.insert(OverlayControlId::BtnSkip, r_skip);
            draw_button(
                rt,
                &self.d2d,
                r_skip,
                "跳过",
                rgba(0xFFFFFF, 0.09),
                Some(rgba(0xD4E99D, 0.32)),
                rgba(0xF1F5F9, 1.0),
                self.hovered_ctrl == Some(OverlayControlId::BtnSkip),
                12.0,
                false,
            );
            rx -= 60.0;

            // Extend +5m when countdown is running
            if snap.countdown.is_some() {
                let r_ext = rect_f(rx - 54.0, foot_y + 3.0, 54.0, 30.0);
                self.hit_boxes.insert(OverlayControlId::BtnExtend5m, r_ext);
                draw_button(
                    rt,
                    &self.d2d,
                    r_ext,
                    "+5分",
                    rgba(0xC0FC49, 0.14),
                    Some(rgba(0xC0FC49, 0.34)),
                    rgba(0xD8FFA3, 1.0),
                    self.hovered_ctrl == Some(OverlayControlId::BtnExtend5m),
                    12.0,
                    true,
                );
            }
        } else {
            // Open Leishen CTA
            let r_open = rect_f(rx - 96.0, foot_y + 3.0, 96.0, 30.0);
            self.hit_boxes.insert(OverlayControlId::BtnOpenLeishen, r_open);
            draw_button(
                rt,
                &self.d2d,
                r_open,
                "打开雷神 ↗",
                if snap.verification.server_paused_but_local_active {
                    rgba(0xFFB020, 1.0)
                } else {
                    rgba(0xC0FC49, 1.0)
                },
                None,
                rgba(0x0A110C, 1.0),
                self.hovered_ctrl == Some(OverlayControlId::BtnOpenLeishen),
                12.0,
                true,
            );
        }

        // Subtle outer border stroke
        stroke_round_rect(
            rt,
            rect_f(0.5, 0.5, w - 1.0, h - 1.0),
            14.0,
            rgba(0xFFFFFF,0.10),
            1.0,
        );

        let _ = (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, brush);
    }
}

fn current_cover(snap: &StateSnapshot) -> Option<String> {
    let game = snap.active_games.first()?;
    if game.game_name.trim().is_empty() || game.is_starting { return None; }
    let path = game.cover_path.as_ref()?;
    let portrait = std::path::Path::new(path).with_file_name("library_600x900.jpg");
    Some(if portrait.is_file() {portrait.to_string_lossy().into_owned()} else {path.clone()})
}

#[cfg(test)]
mod cover_tests {
    use super::*;
    #[test]
    fn idle_ignores_last_game() {
        let snap = crate::demo_snapshot("idle");
        assert!(!snap.last_game_name.is_empty());
        assert_eq!(current_cover(&snap),None);
    }
    #[test]
    fn switching_games_drops_old_cover() {
        let mut snap=crate::demo_snapshot("playing");
        snap.active_games[0].cover_path=Some("example/art.jpg".to_owned());
        assert!(current_cover(&snap).is_some());
        snap.active_games[0].is_starting=true;
        assert_eq!(current_cover(&snap),None);
        snap.active_games[0].is_starting=false;
        snap.active_games[0].game_name="Unknown".to_string();
        snap.active_games[0].cover_path=None;
        assert_eq!(current_cover(&snap),None);
    }
}
