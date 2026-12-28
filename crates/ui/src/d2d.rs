use std::collections::HashMap;
use std::ffi::c_void;
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{BOOL, HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
    D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1LinearGradientBrush,
    ID2D1SolidColorBrush, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
    D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

pub fn rgba(hex: u32, alpha: f32) -> D2D1_COLOR_F {
    let r = ((hex >> 16) & 0xFF) as f32 / 255.0;
    let g = ((hex >> 8) & 0xFF) as f32 / 255.0;
    let b = (hex & 0xFF) as f32 / 255.0;
    D2D1_COLOR_F { r, g, b, a: alpha }
}

pub fn accent_color(kind: &str) -> D2D1_COLOR_F {
    match kind {
        "volt" => rgba(0xB8FF2E, 1.0),
        "cyan" => rgba(0x00D8FF, 1.0),
        "amber" => rgba(0xFFB020, 1.0),
        "danger" => rgba(0xFF4D6D, 1.0),
        _ => rgba(0x94A3B8, 1.0),
    }
}

pub fn rect_f(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

pub fn hit_rect(r: D2D_RECT_F, px: f32, py: f32) -> bool {
    px >= r.left && px <= r.right && py >= r.top && py <= r.bottom
}

/// Enable Windows 11 native DWM rounded corners, dark mode, and custom subtle border glow.
pub fn apply_dwm_chrome(hwnd: HWND, border_rgb: Option<u32>) {
    unsafe {
        let dark: BOOL = BOOL(1);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const _ as *const c_void,
            std::mem::size_of::<BOOL>() as u32,
        );
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const c_void,
            std::mem::size_of_val(&corner) as u32,
        );
        if let Some(rgb) = border_rgb {
            // COLORREF is 0x00BBGGRR
            let r = (rgb >> 16) & 0xFF;
            let g = (rgb >> 8) & 0xFF;
            let b = rgb & 0xFF;
            let colorref: u32 = (b << 16) | (g << 8) | r;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                &colorref as *const _ as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );
        }
    }
}

pub struct D2dSurface {
    pub factory: ID2D1Factory,
    pub dwrite: IDWriteFactory,
    pub wic: Option<IWICImagingFactory>,
    pub rt: Option<ID2D1HwndRenderTarget>,
    pub cover_cache: HashMap<String, Option<ID2D1Bitmap>>,
}

impl D2dSurface {
    pub fn new() -> Result<Self, String> {
        unsafe {
            let factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                    .map_err(|e| format!("D2D1CreateFactory failed: {}", e))?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                .map_err(|e| format!("DWriteCreateFactory failed: {}", e))?;
            let wic: Option<IWICImagingFactory> =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok();
            Ok(Self {
                factory,
                dwrite,
                wic,
                rt: None,
                cover_cache: HashMap::new(),
            })
        }
    }

    pub fn ensure_target(&mut self, hwnd: HWND) -> Result<&ID2D1HwndRenderTarget, String> {
        if self.rt.is_none() {
            unsafe {
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let w = (rc.right - rc.left).max(1) as u32;
                let h = (rc.bottom - rc.top).max(1) as u32;
                // Use D2D1_RENDER_TARGET_TYPE_SOFTWARE to avoid loading ~45 MB GPU UMD drivers
                // for a lightweight 404x226 floating overlay while retaining full Direct2D/DirectWrite fidelity!
                let props = D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    ..Default::default()
                };
                let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd,
                    pixelSize: D2D_SIZE_U { width: w, height: h },
                    presentOptions: D2D1_PRESENT_OPTIONS_NONE,
                };
                let rt = self
                    .factory
                    .CreateHwndRenderTarget(&props, &hwnd_props)
                    .map_err(|e| format!("CreateHwndRenderTarget failed: {}", e))?;
                self.rt = Some(rt);
                self.cover_cache.clear();
            }
        }
        Ok(self.rt.as_ref().unwrap())
    }

    pub fn resize(&mut self, width_px: u32, height_px: u32) {
        if let Some(ref rt) = self.rt {
            unsafe {
                let _ = rt.Resize(&D2D_SIZE_U {
                    width: width_px.max(1),
                    height: height_px.max(1),
                });
            }
        }
    }

    pub fn discard_target(&mut self) {
        self.cover_cache.clear();
        self.rt = None;
    }

    pub fn load_bitmap(&mut self, path: &str) -> Option<ID2D1Bitmap> {
        if let Some(cached) = self.cover_cache.get(path) {
            return cached.clone();
        }
        let bmp = self.decode_wic_bitmap(path);
        if self.cover_cache.len() > 16 {
            self.cover_cache.clear();
        }
        self.cover_cache.insert(path.to_string(), bmp.clone());
        bmp
    }

    fn decode_wic_bitmap(&self, path: &str) -> Option<ID2D1Bitmap> {
        let wic = self.wic.as_ref()?;
        let rt = self.rt.as_ref()?;
        let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let decoder = wic
                .CreateDecoderFromFilename(
                    PCWSTR(wide.as_ptr()),
                    None,
                    windows::Win32::Foundation::GENERIC_READ,
                    WICDecodeMetadataCacheOnDemand,
                )
                .ok()?;
            let frame = decoder.GetFrame(0).ok()?;
            let converter = wic.CreateFormatConverter().ok()?;
            converter
                .Initialize(
                    &frame,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeCustom,
                )
                .ok()?;
            rt.CreateBitmapFromWicBitmap(&converter, None).ok()
        }
    }

    pub fn text_format(
        &self,
        family: &str,
        size: f32,
        weight: DWRITE_FONT_WEIGHT,
        italic: bool,
        align: DWRITE_TEXT_ALIGNMENT,
        valign: DWRITE_PARAGRAPH_ALIGNMENT,
        wrap: bool,
    ) -> Option<IDWriteTextFormat> {
        let fam: Vec<u16> = family.encode_utf16().chain(std::iter::once(0)).collect();
        let locale: Vec<u16> = "zh-CN\0".encode_utf16().collect();
        unsafe {
            let fmt = self
                .dwrite
                .CreateTextFormat(
                    PCWSTR(fam.as_ptr()),
                    None,
                    weight,
                    if italic {
                        DWRITE_FONT_STYLE_ITALIC
                    } else {
                        DWRITE_FONT_STYLE_NORMAL
                    },
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    PCWSTR(locale.as_ptr()),
                )
                .ok()?;
            let _ = fmt.SetTextAlignment(align);
            let _ = fmt.SetParagraphAlignment(valign);
            let _ = fmt.SetWordWrapping(if wrap {
                DWRITE_WORD_WRAPPING_WRAP
            } else {
                DWRITE_WORD_WRAPPING_NO_WRAP
            });
            if !wrap {
                let trim = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                if let Ok(ellipsis) = self.dwrite.CreateEllipsisTrimmingSign(&fmt) {
                    let _ = fmt.SetTrimming(&trim, &ellipsis);
                }
            }
            Some(fmt)
        }
    }
}

pub fn brush(rt: &ID2D1HwndRenderTarget, color: D2D1_COLOR_F) -> Option<ID2D1SolidColorBrush> {
    unsafe { rt.CreateSolidColorBrush(&color, None).ok() }
}

pub fn linear_gradient(
    rt: &ID2D1HwndRenderTarget,
    start: (f32, f32),
    end: (f32, f32),
    stops: &[(f32, D2D1_COLOR_F)],
) -> Option<ID2D1LinearGradientBrush> {
    let d2d_stops: Vec<D2D1_GRADIENT_STOP> = stops
        .iter()
        .map(|&(pos, col)| D2D1_GRADIENT_STOP {
            position: pos,
            color: col,
        })
        .collect();
    unsafe {
        let col = rt
            .CreateGradientStopCollection(&d2d_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
            .ok()?;
        rt.CreateLinearGradientBrush(
            &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F {
                    x: start.0,
                    y: start.1,
                },
                endPoint: D2D_POINT_2F { x: end.0, y: end.1 },
            },
            None,
            &col,
        )
        .ok()
    }
}

pub fn fill_round_rect(
    rt: &ID2D1HwndRenderTarget,
    rect: D2D_RECT_F,
    radius: f32,
    color: D2D1_COLOR_F,
) {
    if let Some(b) = brush(rt, color) {
        let rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            rt.FillRoundedRectangle(&rr, &b);
        }
    }
}

pub fn stroke_round_rect(
    rt: &ID2D1HwndRenderTarget,
    rect: D2D_RECT_F,
    radius: f32,
    color: D2D1_COLOR_F,
    stroke: f32,
) {
    if let Some(b) = brush(rt, color) {
        let rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            rt.DrawRoundedRectangle(&rr, &b, stroke, None);
        }
    }
}

pub fn fill_circle(
    rt: &ID2D1HwndRenderTarget,
    cx: f32,
    cy: f32,
    r: f32,
    color: D2D1_COLOR_F,
) {
    if let Some(b) = brush(rt, color) {
        unsafe {
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy },
                    radiusX: r,
                    radiusY: r,
                },
                &b,
            );
        }
    }
}

pub fn draw_text(
    rt: &ID2D1HwndRenderTarget,
    d2d: &D2dSurface,
    text: &str,
    rect: D2D_RECT_F,
    size: f32,
    bold: bool,
    color: D2D1_COLOR_F,
    align: DWRITE_TEXT_ALIGNMENT,
    valign: DWRITE_PARAGRAPH_ALIGNMENT,
) {
    draw_text_ex(
        rt,
        d2d,
        "Microsoft YaHei UI",
        text,
        rect,
        size,
        if bold {
            DWRITE_FONT_WEIGHT_BOLD
        } else {
            DWRITE_FONT_WEIGHT_NORMAL
        },
        false,
        color,
        align,
        valign,
        false,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn draw_text_ex(
    rt: &ID2D1HwndRenderTarget,
    d2d: &D2dSurface,
    family: &str,
    text: &str,
    rect: D2D_RECT_F,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
    italic: bool,
    color: D2D1_COLOR_F,
    align: DWRITE_TEXT_ALIGNMENT,
    valign: DWRITE_PARAGRAPH_ALIGNMENT,
    wrap: bool,
) {
    let Some(fmt) = d2d.text_format(family, size, weight, italic, align, valign, wrap) else {
        return;
    };
    let Some(b) = brush(rt, color) else {
        return;
    };
    let wide: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        rt.DrawText(&wide, &fmt, &rect, &b, D2D1_DRAW_TEXT_OPTIONS_CLIP, Default::default());
    }
}

pub fn draw_cover_fill(rt: &ID2D1HwndRenderTarget, bmp: &ID2D1Bitmap, dst: D2D_RECT_F, opacity: f32) {
    unsafe {
        let size = bmp.GetSize();
        if size.width <= 0.0 || size.height <= 0.0 {
            return;
        }
        let dst_w = (dst.right - dst.left).max(1.0);
        let dst_h = (dst.bottom - dst.top).max(1.0);
        let scale = (dst_w / size.width).max(dst_h / size.height);
        let src_w = dst_w / scale;
        let src_h = dst_h / scale;
        let sx = (size.width - src_w) * 0.5;
        let sy = (size.height - src_h) * 0.35;
        let src = D2D_RECT_F {
            left: sx.max(0.0),
            top: sy.max(0.0),
            right: (sx + src_w).min(size.width),
            bottom: (sy + src_h).min(size.height),
        };
        rt.DrawBitmap(
            bmp,
            Some(&dst),
            opacity,
            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
            Some(&src),
        );
    }
}

pub fn draw_toggle_switch(
    rt: &ID2D1HwndRenderTarget,
    x: f32,
    y: f32,
    checked: bool,
    enabled: bool,
) -> D2D_RECT_F {
    let w = 38.0;
    let h = 21.0;
    let r = rect_f(x, y, w, h);
    let alpha = if enabled { 1.0 } else { 0.45 };
    let rail = if checked {
        rgba(0xB8FF2E, alpha)
    } else {
        rgba(0x334155, alpha)
    };
    fill_round_rect(rt, r, h * 0.5, rail);
    let knob_x = if checked { x + w - 10.5 } else { x + 10.5 };
    let knob_col = if checked {
        rgba(0x09101A, 1.0)
    } else {
        rgba(0xE2E8F0, alpha)
    };
    fill_circle(rt, knob_x, y + h * 0.5, 7.5, knob_col);
    r
}

pub fn draw_esports_bolt(rt: &ID2D1HwndRenderTarget, x: f32, y: f32, scale: f32, color: D2D1_COLOR_F) {
    let Some(b) = brush(rt, color) else { return };
    unsafe {
        let Ok(factory) = rt.GetFactory() else { return };
        let Ok(geo) = factory.CreatePathGeometry() else { return };
        let Ok(sink) = geo.Open() else { return };
        let pt = |px: f32, py: f32| D2D_POINT_2F {
            x: x + px * scale,
            y: y + py * scale,
        };
        sink.BeginFigure(pt(8.0, 0.0), windows::Win32::Graphics::Direct2D::Common::D2D1_FIGURE_BEGIN_FILLED);
        let pts = [
            pt(19.0, 0.0),
            pt(11.0, 9.0),
            pt(17.0, 9.0),
            pt(3.0, 21.0),
            pt(7.5, 11.5),
            pt(1.5, 11.5),
        ];
        sink.AddLines(&pts);
        sink.EndFigure(windows::Win32::Graphics::Direct2D::Common::D2D1_FIGURE_END_CLOSED);
        let _ = sink.Close();
        rt.FillGeometry(&geo, &b, None);
    }
}

pub fn draw_button(
    rt: &ID2D1HwndRenderTarget,
    d2d: &D2dSurface,
    rect: D2D_RECT_F,
    label: &str,
    bg: D2D1_COLOR_F,
    border: Option<D2D1_COLOR_F>,
    fg: D2D1_COLOR_F,
    hovered: bool,
    font_size: f32,
    bold: bool,
) {
    let fill = if hovered {
        D2D1_COLOR_F {
            r: (bg.r + 0.07).min(1.0),
            g: (bg.g + 0.07).min(1.0),
            b: (bg.b + 0.07).min(1.0),
            a: (bg.a + 0.08).min(1.0),
        }
    } else {
        bg
    };
    fill_round_rect(rt, rect, 8.0, fill);
    if let Some(bc) = border {
        stroke_round_rect(rt, rect, 8.0, bc, 1.0);
    }
    draw_text_ex(
        rt,
        d2d,
        "Microsoft YaHei UI",
        label,
        rect,
        font_size,
        if bold {
            DWRITE_FONT_WEIGHT_BOLD
        } else {
            DWRITE_FONT_WEIGHT_SEMI_BOLD
        },
        false,
        fg,
        DWRITE_TEXT_ALIGNMENT_CENTER,
        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        false,
    );
}

#[allow(dead_code)]
pub fn align_constants() -> (
    DWRITE_TEXT_ALIGNMENT,
    DWRITE_TEXT_ALIGNMENT,
    DWRITE_PARAGRAPH_ALIGNMENT,
) {
    (
        DWRITE_TEXT_ALIGNMENT_LEADING,
        DWRITE_TEXT_ALIGNMENT_TRAILING,
        DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    )
}

#[allow(dead_code)]
pub fn is_valid_interface<T: Interface>(_t: &T) -> bool {
    true
}
