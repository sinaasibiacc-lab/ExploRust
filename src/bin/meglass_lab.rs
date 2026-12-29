#![windows_subsystem = "windows"]

#[path = "../meglass/mod.rs"]
mod meglass;

use std::{cell::RefCell, time::Instant};
use meglass::{MeGlassEngine, MeGlassParams};

use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dwm::*,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::{ReleaseCapture, SetCapture},
            WindowsAndMessaging::*,
        },
    },
};
struct LabState {
    engine: MeGlassEngine,
    params: MeGlassParams,
    dragging: Option<usize>,
    fps: u32,
    frames: u32,
    last_fps_time: Instant,
    text_title: IDWriteTextFormat,
    text_body: IDWriteTextFormat,
    text_small: IDWriteTextFormat,
}

thread_local! {
    static LAB: RefCell<Option<LabState>> = const { RefCell::new(None) };
}

fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

fn fill_rr(ctx: &ID2D1DeviceContext, r: D2D_RECT_F, rad: f32, col: D2D1_COLOR_F) {
    unsafe {
        if let Ok(b) = ctx.CreateSolidColorBrush(&col, None) {
            ctx.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: rad, radiusY: rad }, &b);
        }
    }
}

fn draw_rr(ctx: &ID2D1DeviceContext, r: D2D_RECT_F, rad: f32, fill: D2D1_COLOR_F, border: D2D1_COLOR_F) {
    unsafe {
        let rr = D2D1_ROUNDED_RECT { rect: r, radiusX: rad, radiusY: rad };
        if let Ok(fb) = ctx.CreateSolidColorBrush(&fill, None) { ctx.FillRoundedRectangle(&rr, &fb); }
        if let Ok(bb) = ctx.CreateSolidColorBrush(&border, None) { ctx.DrawRoundedRectangle(&rr, &bb, 1.0, None); }
    }
}

fn draw_txt(ctx: &ID2D1DeviceContext, txt: &str, fmt: &IDWriteTextFormat, r: D2D_RECT_F, col: D2D1_COLOR_F) {
    unsafe {
        let u16s: Vec<u16> = txt.encode_utf16().collect();
        if let Ok(b) = ctx.CreateSolidColorBrush(&col, None) {
            ctx.DrawText(&u16s, fmt, &r, &b, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        }
    }
}

fn slider_rect(i: usize, w: f32) -> D2D_RECT_F {
    let x = (w - 304.0).max(24.0);
    let y = 78.0 + i as f32 * 56.0;
    D2D_RECT_F { left: x + 16.0, top: y + 26.0, right: x + 264.0, bottom: y + 34.0 }
}

fn update_slider(params: &mut MeGlassParams, idx: usize, x: f32, w: f32) {
    let sr = slider_rect(idx, w);
    let t = ((x - sr.left) / (sr.right - sr.left)).clamp(0.0, 1.0);
    match idx {
        0 => params.frost = t,
        1 => params.refraction = t,
        2 => params.saturation = t * 2.2,
        3 => params.tint = t,
        _ => {}
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => unsafe {
            let dark: i32 = 1;
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as _, size_of_val(&dark) as u32);
            let cap: u32 = 0x00_12_12_16;
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, &cap as *const _ as _, size_of_val(&cap) as u32);
            let corners = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corners as *const _ as _, size_of_val(&corners) as u32);

            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let w = (rc.right - rc.left).max(1) as u32;
            let h = (rc.bottom - rc.top).max(1) as u32;

            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap();
            let fmt = |sz: f32, wt: DWRITE_FONT_WEIGHT| {
                let f = dwrite.CreateTextFormat(w!("Segoe UI Variable Text"), None, wt, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, sz, w!("en-us")).unwrap();
                let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                f
            };

            if let Ok(engine) = MeGlassEngine::new(hwnd, w, h) {
                LAB.with(|c| {
                    *c.borrow_mut() = Some(LabState {
                        engine,
                        params: MeGlassParams::default(),
                        dragging: None,
                        fps: 60,
                        frames: 0,
                        last_fps_time: Instant::now(),
                        text_title: fmt(17.0, DWRITE_FONT_WEIGHT_SEMI_BOLD),
                        text_body: fmt(13.0, DWRITE_FONT_WEIGHT_NORMAL),
                        text_small: fmt(11.5, DWRITE_FONT_WEIGHT_NORMAL),
                    });
                });
            }
            let _ = SetTimer(Some(hwnd), 1, 16, None);
            LRESULT(0)
        },
        WM_SIZE => {
            let w = (lparam.0 & 0xFFFF) as u32;
            let h = ((lparam.0 >> 16) & 0xFFFF) as u32;
            LAB.with(|c| {
                if let Some(s) = c.borrow_mut().as_mut() {
                    s.engine.resize(w, h);
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            LAB.with(|c| {
                if let Some(s) = c.borrow_mut().as_mut() {
                    let mut rc = RECT::default();
                    unsafe { let _ = GetClientRect(hwnd, &mut rc); }
                    let w = (rc.right - rc.left) as f32;
                    for i in 0..4 {
                        let sr = slider_rect(i, w);
                        if x >= sr.left - 12.0 && x <= sr.right + 12.0 && y >= sr.top - 14.0 && y <= sr.bottom + 14.0 {
                            s.dragging = Some(i);
                            update_slider(&mut s.params, i, x, w);
                            break;
                        }
                    }
                }
            });
            unsafe { SetCapture(hwnd); }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            LAB.with(|c| {
                if let Some(s) = c.borrow_mut().as_mut() {
                    if let Some(i) = s.dragging {
                        let mut rc = RECT::default();
                        unsafe { let _ = GetClientRect(hwnd, &mut rc); }
                        update_slider(&mut s.params, i, x, (rc.right - rc.left) as f32);
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            LAB.with(|c| {
                if let Some(s) = c.borrow_mut().as_mut() { s.dragging = None; }
            });
            unsafe { let _ = ReleaseCapture(); }
            LRESULT(0)
        }
        WM_TIMER | WM_PAINT => {
            LAB.with(|c| {
                if let Some(s) = c.borrow_mut().as_mut() {
                    s.frames += 1;
                    if s.last_fps_time.elapsed().as_secs_f32() >= 1.0 {
                        s.fps = s.frames;
                        s.frames = 0;
                        s.last_fps_time = Instant::now();
                    }
                    let p = s.params;
                    let fps = s.fps;
                    let tt = s.text_title.clone();
                    let tb = s.text_body.clone();
                    let ts = s.text_small.clone();

                    s.engine.render(hwnd, p, |ctx, w, h| {
                        // نشانگر گوشه‌ی چپ
                        draw_txt(ctx, "MeGlass", &tt, D2D_RECT_F { left: 26.0, top: 20.0, right: 240.0, bottom: 52.0 }, rgba(1.0, 1.0, 1.0, 0.96));
                        draw_txt(ctx, &format!("n = 1.5  •  Live DXGI + HLSL  •  {} FPS", fps), &ts, D2D_RECT_F { left: 26.0, top: 48.0, right: 340.0, bottom: 72.0 }, rgba(1.0, 1.0, 1.0, 0.72));
                        draw_txt(ctx, "Drag this window over text, videos, or icons!", &tb, D2D_RECT_F { left: 26.0, top: h - 42.0, right: 420.0, bottom: h - 16.0 }, rgba(1.0, 1.0, 1.0, 0.80));

                        // کارت کنترل زنده شبیه ویدیو HyperGlass
                        let px = (w - 304.0).max(24.0);
                        let card = D2D_RECT_F { left: px, top: 24.0, right: px + 280.0, bottom: 320.0 };
                        draw_rr(ctx, card, 14.0, rgba(0.05, 0.055, 0.075, 0.68), rgba(1.0, 1.0, 1.0, 0.22));
                        draw_txt(ctx, "MeGlass settings", &tt, D2D_RECT_F { left: px + 16.0, top: 34.0, right: card.right - 16.0, bottom: 64.0 }, rgba(1.0, 1.0, 1.0, 0.96));

                        let sliders = [
                            ("Frost", p.frost, format!("{:.0}", p.frost * 100.0)),
                            ("Edge refraction", p.refraction, format!("{:.0}", p.refraction * 100.0)),
                            ("Color saturation", p.saturation / 2.2, format!("{:.0}%", p.saturation * 100.0)),
                            ("Tint", p.tint, format!("{:.0}", p.tint * 100.0)),
                        ];

                        for (i, (label, val, txt_val)) in sliders.iter().enumerate() {
                            let ly = 78.0 + i as f32 * 56.0;
                            draw_txt(ctx, label, &tb, D2D_RECT_F { left: px + 16.0, top: ly, right: card.right - 70.0, bottom: ly + 22.0 }, rgba(1.0, 1.0, 1.0, 0.88));
                            draw_txt(ctx, txt_val, &ts, D2D_RECT_F { left: card.right - 68.0, top: ly, right: card.right - 16.0, bottom: ly + 22.0 }, rgba(1.0, 0.56, 0.24, 0.98));

                            let sr = slider_rect(i, w);
                            fill_rr(ctx, sr, 4.0, rgba(1.0, 1.0, 1.0, 0.16));
                            let fill_w = (sr.right - sr.left) * val.clamp(0.0, 1.0);
                            fill_rr(ctx, D2D_RECT_F { left: sr.left, top: sr.top, right: sr.left + fill_w, bottom: sr.bottom }, 4.0, rgba(1.0, 0.45, 0.15, 1.0));
                            let kx = sr.left + fill_w;
                            fill_rr(ctx, D2D_RECT_F { left: kx - 7.0, top: sr.top - 4.0, right: kx + 7.0, bottom: sr.bottom + 4.0 }, 7.0, rgba(1.0, 1.0, 1.0, 0.98));
                        }
                    });
                }
            });
            LRESULT(0)
        }
        WM_DESTROY => unsafe {
            let _ = KillTimer(Some(hwnd), 1);
            LAB.with(|c| *c.borrow_mut() = None);
            PostQuitMessage(0);
            LRESULT(0)
        },
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn main() -> Result<()> {
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        let cls = w!("MeGlassLabWindow");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: cls,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            cls,
            w!("MeGlass Lab — Live Refraction"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            880,
            500,
            None,
            None,
            Some(hinst.into()),
            None,
        )?;
        let _ = ShowWindow(hwnd, SW_SHOW);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).into() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}