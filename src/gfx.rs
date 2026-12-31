use std::{cell::RefCell, collections::HashMap};

use windows::{
    core::{w, Interface, PCWSTR, Result},
    Win32::{
        Foundation::{HWND, RECT},
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
        },
        UI::WindowsAndMessaging::GetClientRect,
    },
};

use crate::{
    config::{rgba, with_alpha},
    fs_ops::FileEntry,
    meglass::MeGlassEngine,
    thumbs::{self, ThumbKey},
};

pub const MAX_GPU_CACHE_BYTES: usize = 10 * 1024 * 1024;
const LOW_WATER_GPU_BYTES: usize = 7 * 1024 * 1024;
const MAX_GPU_CACHE_ENTRIES: usize = 180;
const LOW_WATER_GPU_ENTRIES: usize = 128;
const MAX_FIT_CACHE: usize = 512;

#[inline]
pub fn is_shared_icon_key(key: &ThumbKey) -> bool {
    key.path.starts_with("__newicon__")
        || key.path.starts_with("__exticon__")
        || key.path.starts_with("__appicon__")
}

#[inline]
fn can_share_ext_icon(ext: &str, bucket: u32) -> bool {
    if ext.is_empty() || thumbs::is_unique_icon_ext(ext) {
        return false;
    }
    if bucket <= 32 {
        return true;
    }
    !thumbs::is_visual_ext(ext) && !thumbs::is_audio_ext(ext) && ext != "PDF"
}

fn estimate_bmp_bytes(bmp: &ID2D1Bitmap) -> usize {
    let sz = unsafe { bmp.GetPixelSize() };
    (sz.width as usize).saturating_mul(sz.height as usize).saturating_mul(4)
}

fn upload_raw_bmp(ctx: &ID2D1RenderTarget, img: &thumbs::RawThumb) -> Option<ID2D1Bitmap> {
    unsafe {
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        ctx.CreateBitmap(
            D2D_SIZE_U { width: img.w, height: img.h },
            Some(img.bgra.as_ptr() as *const _),
            img.w * 4,
            &props,
        )
        .ok()
    }
}

struct GpuThumbEntry {
    bmp: Option<ID2D1Bitmap>,
    bytes: usize,
    last_used: u64,
}

/// کش تامبنیل GPU مجهز به LRU واقعی مبتنی بر شماره فریم:
/// آیتم‌های در حال نمایش هرگز پاک نمی‌شوند (پایان گلیچ لود/پاک/لود).
pub struct GpuThumbCache {
    map: HashMap<ThumbKey, GpuThumbEntry>,
    total_bytes: usize,
    frame: u64,
}

impl GpuThumbCache {
    pub fn new() -> Self {
        Self {
            map: HashMap::new(),
            total_bytes: 0,
            frame: 1,
        }
    }

    #[inline]
    pub fn begin_frame(&mut self) {
        self.frame = self.frame.wrapping_add(1);
    }

    #[inline]
    pub fn contains_key(&self, key: &ThumbKey) -> bool {
        self.map.contains_key(key)
    }

    #[inline]
    pub fn get(&mut self, key: &ThumbKey) -> Option<Option<ID2D1Bitmap>> {
        let frame = self.frame;
        let entry = self.map.get_mut(key)?;
        entry.last_used = frame;
        Some(entry.bmp.clone())
    }

    pub fn insert(&mut self, key: ThumbKey, bmp: Option<ID2D1Bitmap>) {
        let bytes = bmp.as_ref().map(estimate_bmp_bytes).unwrap_or(0);
        if let Some(old) = self.map.insert(
            key,
            GpuThumbEntry {
                bmp,
                bytes,
                last_used: self.frame,
            },
        ) {
            self.total_bytes = self.total_bytes.saturating_sub(old.bytes);
        }
        self.total_bytes = self.total_bytes.saturating_add(bytes);
    }

    pub fn flush_pending(
        &mut self,
        ctx: &ID2D1RenderTarget,
        raw_cache: &mut HashMap<ThumbKey, Option<thumbs::RawThumb>>,
    ) {
        if raw_cache.is_empty() {
            return;
        }
        for (key, raw_opt) in raw_cache.drain() {
            if self.map.contains_key(&key) {
                continue;
            }
            let bmp = raw_opt.as_ref().and_then(|img| upload_raw_bmp(ctx, img));
            self.insert(key, bmp);
        }
        if raw_cache.capacity() > 64 {
            raw_cache.shrink_to(32);
        }
        self.evict_if_needed();
    }

    fn evict_if_needed(&mut self) {
        if self.total_bytes <= MAX_GPU_CACHE_BYTES && self.map.len() <= MAX_GPU_CACHE_ENTRIES {
            return;
        }
        let cur_frame = self.frame;
        let mut victims: Vec<(u64, ThumbKey)> = self
            .map
            .iter()
            .filter(|(k, v)| {
                !is_shared_icon_key(k) && cur_frame.saturating_sub(v.last_used) > 4
            })
            .map(|(k, v)| (v.last_used, k.clone()))
            .collect();

        if victims.is_empty() {
            return;
        }
        victims.sort_unstable_by_key(|(lu, _)| *lu);

        for (_, key) in victims {
            if self.total_bytes <= LOW_WATER_GPU_BYTES && self.map.len() <= LOW_WATER_GPU_ENTRIES {
                break;
            }
            if let Some(removed) = self.map.remove(&key) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
            }
        }
        if self.map.capacity() > self.map.len() * 2 + 64 {
            self.map.shrink_to(self.map.len() + 32);
        }
    }

    /// هنگام تغییر پوشه: تامبنیل‌های پوشه قبلی آزاد می‌شوند ولی آیکون‌های مشترک باقی می‌مانند.
    pub fn clear_folder(&mut self) {
        let mut new_bytes = 0usize;
        self.map.retain(|k, v| {
            let keep = is_shared_icon_key(k);
            if keep {
                new_bytes = new_bytes.saturating_add(v.bytes);
            }
            keep
        });
        self.total_bytes = new_bytes;
        self.map.shrink_to(64);
    }

    /// فقط در صورت ریست‌شدن RenderTarget (Device Lost)
    pub fn clear_all(&mut self) {
        self.map.clear();
        self.total_bytes = 0;
    }
}

pub struct Painter<'a> {
    pub ctx: &'a ID2D1RenderTarget,
    brush: ID2D1SolidColorBrush,
}

impl<'a> Painter<'a> {
    pub fn new(ctx: &'a ID2D1RenderTarget) -> Option<Self> {
        Some(Self {
            ctx,
            brush: unsafe { ctx.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 1.0), None).ok()? },
        })
    }

    #[inline]
    pub fn set(&self, col: D2D1_COLOR_F) {
        unsafe { self.brush.SetColor(&col); }
    }

    #[inline]
    pub fn fill_rect(&self, l: f32, t: f32, r: f32, b: f32, col: D2D1_COLOR_F) {
        if col.a <= 0.002 { return; }
        self.set(col);
        unsafe { self.ctx.FillRectangle(&D2D_RECT_F { left: l, top: t, right: r, bottom: b }, &self.brush); }
    }

    #[inline]
    pub fn fill_rr(&self, rect: D2D_RECT_F, rad: f32, col: D2D1_COLOR_F) {
        if col.a <= 0.002 { return; }
        self.set(col);
        unsafe { self.ctx.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect, radiusX: rad, radiusY: rad }, &self.brush); }
    }

    #[inline]
    pub fn draw_rr(&self, rect: D2D_RECT_F, rad: f32, fill: D2D1_COLOR_F, border: D2D1_COLOR_F) {
        let rr = D2D1_ROUNDED_RECT { rect, radiusX: rad, radiusY: rad };
        if fill.a > 0.002 {
            self.set(fill);
            unsafe { self.ctx.FillRoundedRectangle(&rr, &self.brush); }
        }
        if border.a > 0.002 {
            self.set(border);
            unsafe { self.ctx.DrawRoundedRectangle(&rr, &self.brush, 1.0, None); }
        }
    }

    #[inline]
    pub fn text(&self, s: &str, fmt: &IDWriteTextFormat, rect: D2D_RECT_F, col: D2D1_COLOR_F) {
        if col.a <= 0.002 || s.is_empty() { return; }
        self.set(col);
        let mut stack = [0u16; 128];
        let mut n = 0usize;
        let mut overflow = false;
        for u in s.encode_utf16() {
            if n < stack.len() {
                stack[n] = u;
                n += 1;
            } else {
                overflow = true;
                break;
            }
        }
        if !overflow {
            unsafe {
                self.ctx.DrawText(
                    &stack[..n],
                    fmt,
                    &rect,
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
            return;
        }
        let u16s: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            self.ctx.DrawText(
                &u16s,
                fmt,
                &rect,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_item_shell_icon(
        &self,
        hwnd: HWND,
        raw_cache: &HashMap<ThumbKey, Option<thumbs::RawThumb>>,
        gpu_cache: &mut GpuThumbCache,
        x: f32,
        y: f32,
        size: f32,
        ext: &str,
        a: f32,
    ) -> bool {
        let key = ThumbKey {
            path: format!("__newicon__{ext}"),
            size: 32,
            icon_only: true,
        };
        if let Some(bmp) = get_or_upload_bmp(hwnd, self.ctx, raw_cache, gpu_cache, &key, false) {
            self.draw_bitmap_contain(&bmp, D2D_RECT_F { left: x, top: y, right: x + size, bottom: y + size }, a);
            return true;
        }
        false
    }

    #[allow(clippy::too_many_arguments)]
    pub fn app_shell_icon(
        &self,
        raw_cache: &HashMap<ThumbKey, Option<thumbs::RawThumb>>,
        gpu_cache: &mut GpuThumbCache,
        x: f32,
        y: f32,
        size: f32,
        brand: &str,
        a: f32,
    ) -> bool {
        let key = ThumbKey {
            path: format!("__appicon__{brand}"),
            size: 32,
            icon_only: true,
        };
        if let Some(cached) = gpu_cache.get(&key) {
            if let Some(bmp) = cached {
                self.draw_bitmap_contain(&bmp, D2D_RECT_F { left: x, top: y, right: x + size, bottom: y + size }, a);
                return true;
            }
            return false;
        }
        if let Some(raw_opt) = raw_cache.get(&key) {
            let bmp = raw_opt.as_ref().and_then(|img| upload_raw_bmp(self.ctx, img));
            gpu_cache.insert(key, bmp.clone());
            if let Some(b) = bmp {
                self.draw_bitmap_contain(&b, D2D_RECT_F { left: x, top: y, right: x + size, bottom: y + size }, a);
                return true;
            }
        }
        false
    }

    pub fn draw_ctx_brand_icon(&self, fonts: &UiFonts, x: f32, y: f32, size: f32, brand: &str, a: f32) {
        let r = D2D_RECT_F { left: x, top: y, right: x + size, bottom: y + size };
        let mx = x + size * 0.5;
        let my = y + size * 0.5;
        match brand {
            "shield" => {
                // سپر UAC آبی/زرد ویندوز
                let w2 = size * 0.44;
                self.fill_rr(D2D_RECT_F { left: mx - w2, top: y + 1.0, right: mx, bottom: my }, 2.0, with_alpha(rgba(0.14, 0.56, 0.96, 1.0), a));
                self.fill_rr(D2D_RECT_F { left: mx, top: y + 1.0, right: mx + w2, bottom: my }, 2.0, with_alpha(rgba(0.98, 0.80, 0.18, 1.0), a));
                self.fill_rr(D2D_RECT_F { left: mx - w2 * 0.88, top: my - 1.0, right: mx, bottom: y + size - 1.5 }, 3.5, with_alpha(rgba(0.98, 0.80, 0.18, 1.0), a));
                self.fill_rr(D2D_RECT_F { left: mx, top: my - 1.0, right: mx + w2 * 0.88, bottom: y + size - 1.5 }, 3.5, with_alpha(rgba(0.14, 0.56, 0.96, 1.0), a));
            }
            "winrar" => {
                let h3 = (size - 2.0) / 3.0;
                self.fill_rect(x + 1.0, y + 1.0, x + size - 1.0, y + 1.0 + h3, with_alpha(rgba(0.76, 0.16, 0.38, 1.0), a));
                self.fill_rect(x + 1.0, y + 1.0 + h3, x + size - 1.0, y + 1.0 + h3 * 2.0, with_alpha(rgba(0.18, 0.38, 0.84, 1.0), a));
                self.fill_rect(x + 1.0, y + 1.0 + h3 * 2.0, x + size - 1.0, y + size - 1.0, with_alpha(rgba(0.16, 0.66, 0.36, 1.0), a));
                self.fill_rect(x + size * 0.40, y + 0.5, x + size * 0.60, y + size - 0.5, with_alpha(rgba(0.96, 0.82, 0.30, 0.98), a));
            }
            "terminal" => {
                self.draw_rr(r, 3.0, with_alpha(rgba(0.14, 0.16, 0.20, 1.0), a), with_alpha(rgba(0.65, 0.70, 0.78, 0.65), a));
                self.text("\u{E756}", &fonts.icon_win, r, with_alpha(rgba(0.94, 0.96, 0.99, 1.0), a));
            }
            "vs" => {
                self.fill_rr(r, 3.0, with_alpha(rgba(0.42, 0.24, 0.72, 1.0), a));
                self.text("VS", &fonts.center_small, r, with_alpha(rgba(1.0, 1.0, 1.0, 1.0), a));
            }
            "git" => {
                // الماس رنگی Git
                let q = size * 0.42;
                self.fill_rr(D2D_RECT_F { left: mx - q, top: y + 1.0, right: mx, bottom: my }, 2.0, with_alpha(rgba(0.94, 0.32, 0.24, 1.0), a));
                self.fill_rr(D2D_RECT_F { left: mx, top: y + 1.0, right: mx + q, bottom: my }, 2.0, with_alpha(rgba(0.28, 0.68, 0.98, 1.0), a));
                self.fill_rr(D2D_RECT_F { left: mx - q, top: my, right: mx, bottom: y + size - 1.0 }, 2.0, with_alpha(rgba(0.32, 0.80, 0.44, 1.0), a));
                self.fill_rr(D2D_RECT_F { left: mx, top: my, right: mx + q, bottom: y + size - 1.0 }, 2.0, with_alpha(rgba(0.98, 0.78, 0.22, 1.0), a));
            }
            "sharehub" => {
                self.draw_rr(r, 4.0, with_alpha(rgba(0.10, 0.16, 0.24, 0.95), a), with_alpha(rgba(0.20, 0.80, 0.76, 0.85), a));
                self.text("\u{E72D}", &fonts.icon_win, r, with_alpha(rgba(0.36, 0.88, 0.86, 1.0), a));
            }
            "notepad" => {
                self.draw_rr(
                    D2D_RECT_F { left: x + 2.0, top: y + 1.0, right: x + size - 2.0, bottom: y + size - 1.0 },
                    2.5,
                    with_alpha(rgba(0.46, 0.80, 0.96, 1.0), a),
                    with_alpha(rgba(0.14, 0.44, 0.68, 0.9), a),
                );
                self.fill_rect(x + 2.0, y + 1.0, x + size - 2.0, y + 4.2, with_alpha(rgba(0.10, 0.44, 0.66, 1.0), a));
                self.fill_rect(x + 4.5, y + 6.5, x + size - 4.5, y + 7.8, with_alpha(rgba(0.08, 0.22, 0.34, 0.75), a));
                self.fill_rect(x + 4.5, y + 9.5, x + size - 4.5, y + 10.8, with_alpha(rgba(0.08, 0.22, 0.34, 0.75), a));
                self.fill_rect(x + 4.5, y + 12.5, x + size - 6.0, y + 13.8, with_alpha(rgba(0.08, 0.22, 0.34, 0.65), a));
            }
            "share" => {
                self.text("\u{E72D}", &fonts.icon_sm, r, with_alpha(rgba(0.92, 0.94, 0.98, 0.95), a));
            }
            _ => {}
        }
    }

    pub fn draw_bitmap_contain(&self, bmp: &ID2D1Bitmap, slot: D2D_RECT_F, alpha: f32) {
        let sz = unsafe { bmp.GetSize() };
        if sz.width <= 0.0 || sz.height <= 0.0 { return; }
        let (sw, sh) = ((slot.right - slot.left).max(1.0), (slot.bottom - slot.top).max(1.0));
        let scale = (sw / sz.width).min(sh / sz.height);
        let (dw, dh) = (sz.width * scale, sz.height * scale);
        let (dl, dt) = (slot.left + (sw - dw) * 0.5, slot.top + (sh - dh) * 0.5);
        unsafe {
            self.ctx.DrawBitmap(
                bmp,
                Some(&D2D_RECT_F { left: dl, top: dt, right: dl + dw, bottom: dt + dh }),
                alpha,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }
    }

    pub fn folder_icon(&self, x: f32, y: f32, size: f32, a: f32) {
        let (s, top) = (size / 18.0, y + size * 0.10);
        self.fill_rr(D2D_RECT_F { left: x, top, right: x + 8.6 * s, bottom: top + 5.2 * s }, (1.6 * s).max(1.2), with_alpha(rgba(0.84, 0.58, 0.14, 1.0), a));
        self.fill_rr(D2D_RECT_F { left: x, top: top + 2.6 * s, right: x + 18.0 * s, bottom: top + 14.4 * s }, (2.2 * s).max(1.8), with_alpha(rgba(0.99, 0.78, 0.24, 1.0), a));
        self.fill_rr(D2D_RECT_F { left: x + 0.9 * s, top: top + 3.2 * s, right: x + 17.1 * s, bottom: top + 5.4 * s }, (1.1 * s).max(0.8), with_alpha(rgba(1.0, 0.92, 0.58, 0.42), a));
    }

    pub fn file_icon(&self, x: f32, y: f32, size: f32, ext: &str, a: f32) {
        let s = size / 18.0;
        let accent = match ext {
            "RS" => rgba(0.98, 0.48, 0.24, 0.98),
            "TOML" | "JSON" | "YAML" => rgba(0.36, 0.76, 1.0, 0.98),
            "MP3" | "FLAC" | "WAV" => rgba(0.28, 0.88, 0.70, 0.98),
            "PDF" => rgba(0.96, 0.36, 0.38, 0.98),
            "PSD" => rgba(0.34, 0.62, 1.0, 0.98),
            "MP4" | "MKV" | "MOV" => rgba(0.76, 0.50, 0.98, 0.98),
            "PNG" | "JPG" | "JPEG" | "WEBP" => rgba(0.42, 0.86, 0.98, 0.98),
            "ZIP" | "RAR" | "7Z" => rgba(0.98, 0.76, 0.28, 0.98),
            "MD" | "TXT" => rgba(0.86, 0.90, 0.94, 0.90),
            _ => rgba(0.62, 0.70, 0.78, 0.85),
        };
        self.draw_rr(
            D2D_RECT_F { left: x + 2.0 * s, top: y + 0.8 * s, right: x + 16.0 * s, bottom: y + 16.6 * s },
            (2.2 * s).max(1.8),
            with_alpha(rgba(0.92, 0.95, 1.0, 0.14), a),
            with_alpha(rgba(1.0, 1.0, 1.0, 0.38), a),
        );
        self.fill_rect(x + 4.4 * s, y + 6.0 * s, x + 13.6 * s, y + 7.9 * s, with_alpha(accent, a));
        self.fill_rect(x + 4.4 * s, y + 9.8 * s, x + 11.4 * s, y + 11.2 * s, with_alpha(rgba(1.0, 1.0, 1.0, 0.44), a));
    }

    pub fn new_item_icon(&self, fonts: &UiFonts, x: f32, y: f32, size: f32, ext: &str, a: f32) {
        let le = ext.to_ascii_lowercase();
        let rect = D2D_RECT_F { left: x + 1.0, top: y + 1.0, right: x + size - 1.0, bottom: y + size - 1.0 };
        match le.as_str() {
            ".lnk" => {
                self.draw_rr(rect, 3.0, with_alpha(rgba(0.95, 0.97, 1.0, 0.94), a), with_alpha(rgba(0.18, 0.54, 0.94, 0.9), a));
                self.text("\u{E72A}", &fonts.icon_win, rect, with_alpha(rgba(0.08, 0.45, 0.90, 1.0), a));
            }
            ".docx" | ".doc" => {
                self.fill_rr(rect, 3.0, with_alpha(rgba(0.16, 0.44, 0.82, 1.0), a));
                self.text("W", &fonts.center_small, rect, with_alpha(rgba(1.0, 1.0, 1.0, 1.0), a));
            }
            ".xlsx" | ".xls" => {
                self.fill_rr(rect, 3.0, with_alpha(rgba(0.13, 0.56, 0.31, 1.0), a));
                self.text("X", &fonts.center_small, rect, with_alpha(rgba(1.0, 1.0, 1.0, 1.0), a));
            }
            ".pptx" | ".ppt" => {
                self.fill_rr(rect, 3.0, with_alpha(rgba(0.84, 0.33, 0.16, 1.0), a));
                self.text("P", &fonts.center_small, rect, with_alpha(rgba(1.0, 1.0, 1.0, 1.0), a));
            }
            ".accdb" | ".mdb" => {
                self.fill_rr(rect, 3.0, with_alpha(rgba(0.64, 0.22, 0.26, 1.0), a));
                self.text("A", &fonts.center_small, rect, with_alpha(rgba(1.0, 1.0, 1.0, 1.0), a));
            }
            ".pub" => {
                self.fill_rr(rect, 3.0, with_alpha(rgba(0.05, 0.52, 0.49, 1.0), a));
                self.text("Pu", &fonts.center_small, rect, with_alpha(rgba(1.0, 1.0, 1.0, 1.0), a));
            }
            ".rar" | ".zip" | ".7z" => {
                let h3 = (size - 4.0) / 3.0;
                self.fill_rect(x + 2.0, y + 2.0, x + size - 2.0, y + 2.0 + h3, with_alpha(rgba(0.76, 0.16, 0.38, 1.0), a));
                self.fill_rect(x + 2.0, y + 2.0 + h3, x + size - 2.0, y + 2.0 + h3 * 2.0, with_alpha(rgba(0.18, 0.36, 0.80, 1.0), a));
                self.fill_rect(x + 2.0, y + 2.0 + h3 * 2.0, x + size - 2.0, y + size - 2.0, with_alpha(rgba(0.18, 0.64, 0.36, 1.0), a));
                self.fill_rect(x + size * 0.42, y + 1.5, x + size * 0.58, y + size - 1.5, with_alpha(rgba(0.95, 0.82, 0.32, 0.95), a));
            }
            ".bmp" | ".png" | ".jpg" | ".jpeg" => {
                self.draw_rr(rect, 3.0, with_alpha(rgba(0.92, 0.96, 1.0, 0.92), a), with_alpha(rgba(0.30, 0.58, 0.92, 0.8), a));
                self.fill_rect(x + 3.5, y + size * 0.55, x + size - 3.5, y + size - 3.5, with_alpha(rgba(0.14, 0.52, 0.88, 1.0), a));
            }
            ".txt" | ".md" | ".rtf" => {
                self.draw_rr(rect, 2.5, with_alpha(rgba(0.92, 0.94, 0.97, 0.90), a), with_alpha(rgba(0.60, 0.66, 0.75, 0.80), a));
                self.fill_rect(x + 4.0, y + 5.5, x + size - 4.0, y + 7.0, with_alpha(rgba(0.35, 0.40, 0.48, 0.85), a));
                self.fill_rect(x + 4.0, y + 9.0, x + size - 4.0, y + 10.5, with_alpha(rgba(0.35, 0.40, 0.48, 0.85), a));
                self.fill_rect(x + 4.0, y + 12.5, x + size - 6.5, y + 14.0, with_alpha(rgba(0.35, 0.40, 0.48, 0.70), a));
            }
            _ => self.file_icon(x, y, size, ext.trim_start_matches('.').to_uppercase().as_str(), a),
        }
    }
}

pub fn thumb_bucket(size: f32) -> u32 {
    if size >= 72.0 { 160 } else if size >= 34.0 { 96 } else { 32 }
}

pub fn get_or_upload_bmp(
    hwnd: HWND,
    ctx: &ID2D1RenderTarget,
    raw_cache: &HashMap<ThumbKey, Option<thumbs::RawThumb>>,
    gpu_cache: &mut GpuThumbCache,
    key: &ThumbKey,
    is_audio: bool,
) -> Option<ID2D1Bitmap> {
    if let Some(cached) = gpu_cache.get(key) {
        return cached;
    }
    if let Some(raw_opt) = raw_cache.get(key) {
        let bmp = raw_opt.as_ref().and_then(|img| upload_raw_bmp(ctx, img));
        gpu_cache.insert(key.clone(), bmp.clone());
        return bmp;
    }
    thumbs::request(hwnd, &key.path, key.size, key.icon_only, is_audio);
    None
}

#[allow(clippy::too_many_arguments)]
fn get_or_request_shared(
    hwnd: HWND,
    ctx: &ID2D1RenderTarget,
    raw_cache: &HashMap<ThumbKey, Option<thumbs::RawThumb>>,
    gpu_cache: &mut GpuThumbCache,
    key_path: String,
    src_path: &str,
    size: u32,
    icon_only: bool,
    is_audio: bool,
) -> Option<ID2D1Bitmap> {
    let key = ThumbKey { path: key_path, size, icon_only };
    if let Some(cached) = gpu_cache.get(&key) {
        return cached;
    }
    if let Some(raw_opt) = raw_cache.get(&key) {
        let bmp = raw_opt.as_ref().and_then(|img| upload_raw_bmp(ctx, img));
        gpu_cache.insert(key, bmp.clone());
        return bmp;
    }
    thumbs::request_as(hwnd, &key.path, src_path, size, icon_only, is_audio);
    None
}

/// حالت Always show icons, never thumbnails با اشتراک‌گذاری آیکون بر اساس پسوند
#[allow(clippy::too_many_arguments)]
pub fn draw_icon_only_shared(
    hwnd: HWND,
    p: &Painter,
    raw_cache: &HashMap<ThumbKey, Option<thumbs::RawThumb>>,
    gpu_cache: &mut GpuThumbCache,
    entry: &FileEntry,
    x: f32,
    y: f32,
    size: f32,
    alpha: f32,
) {
    let bucket = thumb_bucket(size);
    if entry.is_dir && bucket <= 32 {
        p.folder_icon(x, y, size, alpha);
        return;
    }
    if !entry.is_dir && entry.ext.is_empty() {
        p.file_icon(x, y, size, "", alpha);
        return;
    }
    let key_path = if !entry.is_dir && !thumbs::is_unique_icon_ext(&entry.ext) {
        format!("__exticon__{}", entry.ext)
    } else {
        entry.full_path.clone()
    };
    let slot = D2D_RECT_F { left: x, top: y, right: x + size, bottom: y + size };
    if let Some(bmp) = get_or_request_shared(hwnd, p.ctx, raw_cache, gpu_cache, key_path, &entry.full_path, bucket, true, false) {
        p.draw_bitmap_contain(&bmp, slot, alpha);
    } else if entry.is_dir {
        p.folder_icon(x, y, size, alpha);
    } else {
        p.file_icon(x, y, size, &entry.ext, alpha);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_entry_visual(
    hwnd: HWND,
    p: &Painter,
    raw_cache: &HashMap<ThumbKey, Option<thumbs::RawThumb>>,
    gpu_cache: &mut GpuThumbCache,
    entry: &FileEntry,
    x: f32,
    y: f32,
    size: f32,
    alpha: f32,
    want_badge: bool,
) {
    let bucket = thumb_bucket(size);
    if entry.is_dir && bucket <= 32 {
        p.folder_icon(x, y, size, alpha);
        return;
    }
    let slot = D2D_RECT_F { left: x, top: y, right: x + size, bottom: y + size };
    let (key_path, icon_only, is_audio) = if !entry.is_dir && can_share_ext_icon(&entry.ext, bucket) {
        (format!("__exticon__{}", entry.ext), true, false)
    } else if !entry.is_dir && entry.ext.is_empty() && bucket <= 32 {
        p.file_icon(x, y, size, "", alpha);
        return;
    } else {
        (entry.full_path.clone(), false, !entry.is_dir && thumbs::is_audio_ext(&entry.ext))
    };

    if let Some(bmp) = get_or_request_shared(hwnd, p.ctx, raw_cache, gpu_cache, key_path, &entry.full_path, bucket, icon_only, is_audio) {
        p.draw_bitmap_contain(&bmp, slot, alpha);
    } else if entry.is_dir {
        p.folder_icon(x, y, size, alpha);
    } else {
        p.file_icon(x, y, size, &entry.ext, alpha);
    }

    if want_badge && !entry.is_dir && thumbs::is_visual_ext(&entry.ext) {
        let bkey_path = if thumbs::is_unique_icon_ext(&entry.ext) {
            entry.full_path.clone()
        } else {
            format!("__exticon__{}", entry.ext)
        };
        if let Some(bbmp) = get_or_request_shared(hwnd, p.ctx, raw_cache, gpu_cache, bkey_path, &entry.full_path, 32, true, false) {
            let bsz = (size * 0.34).clamp(16.0, 32.0);
            p.draw_bitmap_contain(
                &bbmp,
                D2D_RECT_F { left: x + size - bsz + 2.0, top: y + size - bsz + 2.0, right: x + size + 2.0, bottom: y + size + 2.0 },
                alpha,
            );
        }
    }
}

pub struct ClassicBackend {
    factory: ID2D1Factory,
    pub rt: Option<ID2D1HwndRenderTarget>,
}

impl ClassicBackend {
    pub fn new(hwnd: HWND) -> Result<Self> {
        let factory: ID2D1Factory = unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        let rt = Self::create_rt(&factory, hwnd).ok();
        Ok(Self { factory, rt })
    }
    fn create_rt(factory: &ID2D1Factory, hwnd: HWND) -> Result<ID2D1HwndRenderTarget> {
        unsafe {
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd,
                pixelSize: D2D_SIZE_U { width: (rc.right - rc.left).max(1) as u32, height: (rc.bottom - rc.top).max(1) as u32 },
                presentOptions: D2D1_PRESENT_OPTIONS_NONE,
            };
            let rt = factory.CreateHwndRenderTarget(&rt_props, &hwnd_props)?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            Ok(rt)
        }
    }
    pub fn resize(&mut self, w: u32, h: u32) {
        if let Some(rt) = &self.rt {
            unsafe { let _ = rt.Resize(&D2D_SIZE_U { width: w.max(1), height: h.max(1) }); }
        }
    }
    pub fn render(&mut self, hwnd: HWND, draw_ui: impl FnOnce(&ID2D1RenderTarget)) -> bool {
        let mut recreated = false;
        if self.rt.is_none() {
            self.rt = Self::create_rt(&self.factory, hwnd).ok();
            recreated = true;
        }
        let Some(rt) = self.rt.clone() else { return recreated };
        unsafe {
            rt.BeginDraw();
            draw_ui(&rt);
            if rt.EndDraw(None, None).is_err() {
                self.rt = None;
                recreated = true;
            }
        }
        recreated
    }
}

pub enum RenderBackend {
    Classic(ClassicBackend),
    MeGlass(MeGlassEngine),
}

pub struct UiFonts {
    dwrite: IDWriteFactory,
    fit_cache: RefCell<HashMap<(usize, String, i32, i32), String>>,
    pub body: IDWriteTextFormat,
    pub bold: IDWriteTextFormat,
    pub small: IDWriteTextFormat,
    pub semi: IDWriteTextFormat,
    pub title: IDWriteTextFormat,
    pub wrap_center: IDWriteTextFormat,
    pub center_small: IDWriteTextFormat,
    pub center_semi: IDWriteTextFormat,
    pub icon_win: IDWriteTextFormat,
    pub icon_sm: IDWriteTextFormat,
    pub icon_md: IDWriteTextFormat,
    pub icon_lg: IDWriteTextFormat,
}

impl UiFonts {
    pub fn new() -> Result<Self> {
        unsafe {
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let make_fmt = |family: PCWSTR, size: f32, weight: DWRITE_FONT_WEIGHT, center: bool, wrap: bool| -> Result<IDWriteTextFormat> {
                let f = dwrite.CreateTextFormat(family, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us"))?;
                let _ = f.SetParagraphAlignment(if wrap { DWRITE_PARAGRAPH_ALIGNMENT_NEAR } else { DWRITE_PARAGRAPH_ALIGNMENT_CENTER });
                if center { let _ = f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER); }
                let _ = f.SetWordWrapping(if wrap { DWRITE_WORD_WRAPPING_WRAP } else { DWRITE_WORD_WRAPPING_NO_WRAP });
                Ok(f)
            };
            Ok(Self {
                dwrite: dwrite.clone(),
                fit_cache: RefCell::new(HashMap::new()),
                body: make_fmt(w!("Segoe UI Variable Text"), 13.0, DWRITE_FONT_WEIGHT_NORMAL, false, false)?,
                bold: make_fmt(w!("Segoe UI Variable Text"), 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, false, false)?,
                small: make_fmt(w!("Segoe UI Variable Text"), 11.5, DWRITE_FONT_WEIGHT_NORMAL, false, false)?,
                semi: make_fmt(w!("Segoe UI Variable Text"), 12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, false, false)?,
                title: make_fmt(w!("Segoe UI Variable Text"), 13.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, false, false)?,
                wrap_center: make_fmt(w!("Segoe UI Variable Text"), 12.0, DWRITE_FONT_WEIGHT_NORMAL, true, true)?,
                center_small: make_fmt(w!("Segoe UI Variable Text"), 11.0, DWRITE_FONT_WEIGHT_NORMAL, true, false)?,
                center_semi: make_fmt(w!("Segoe UI Variable Text"), 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, true, false)?,
                icon_win: make_fmt(w!("Segoe Fluent Icons"), 10.5, DWRITE_FONT_WEIGHT_NORMAL, true, false)?,
                icon_sm: make_fmt(w!("Segoe Fluent Icons"), 13.0, DWRITE_FONT_WEIGHT_NORMAL, true, false)?,
                icon_md: make_fmt(w!("Segoe Fluent Icons"), 15.5, DWRITE_FONT_WEIGHT_NORMAL, true, false)?,
                icon_lg: make_fmt(w!("Segoe Fluent Icons"), 24.0, DWRITE_FONT_WEIGHT_NORMAL, true, false)?,
            })
        }
    }

    pub fn clear_fit_cache(&self) {
        let mut c = self.fit_cache.borrow_mut();
        c.clear();
        if c.capacity() > 128 {
            c.shrink_to(64);
        }
    }

    pub fn measure_width(&self, fmt: &IDWriteTextFormat, text: &str) -> f32 {
        let mut stack = [0u16; 128];
        let mut n = 0usize;
        let mut overflow = false;
        for u in text.encode_utf16() {
            if n < stack.len() {
                stack[n] = u;
                n += 1;
            } else {
                overflow = true;
                break;
            }
        }
        unsafe {
            let layout_res = if !overflow {
                self.dwrite.CreateTextLayout(&stack[..n], fmt, 2000.0, 40.0)
            } else {
                let u16s: Vec<u16> = text.encode_utf16().collect();
                self.dwrite.CreateTextLayout(&u16s, fmt, 2000.0, 40.0)
            };
            let Ok(layout) = layout_res else {
                return text.len() as f32 * 7.2;
            };
            let mut m = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut m).is_ok() { m.widthIncludingTrailingWhitespace } else { text.len() as f32 * 7.2 }
        }
    }

    pub fn fits_in(&self, fmt: &IDWriteTextFormat, text: &str, max_w: f32, max_h: f32) -> bool {
        let mut stack = [0u16; 128];
        let mut n = 0usize;
        let mut overflow = false;
        for u in text.encode_utf16() {
            if n < stack.len() {
                stack[n] = u;
                n += 1;
            } else {
                overflow = true;
                break;
            }
        }
        unsafe {
            let layout_res = if !overflow {
                self.dwrite.CreateTextLayout(&stack[..n], fmt, max_w.max(1.0), 400.0)
            } else {
                let u16s: Vec<u16> = text.encode_utf16().collect();
                self.dwrite.CreateTextLayout(&u16s, fmt, max_w.max(1.0), 400.0)
            };
            let Ok(layout) = layout_res else {
                return true;
            };
            let mut m = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut m).is_err() {
                return true;
            }
            m.height <= max_h + 1.0
        }
    }

    pub fn fit_name(&self, fmt: &IDWriteTextFormat, name: &str, max_w: f32, max_h: f32) -> String {
        let key = (fmt.as_raw() as usize, name.to_string(), max_w.round() as i32, max_h.round() as i32);
        if let Some(hit) = self.fit_cache.borrow().get(&key) {
            return hit.clone();
        }
        let fitted = self.compute_fit_name(fmt, name, max_w, max_h);
        let mut cache = self.fit_cache.borrow_mut();
        if cache.len() >= MAX_FIT_CACHE {
            cache.clear();
        }
        cache.insert(key, fitted.clone());
        fitted
    }

    fn compute_fit_name(&self, fmt: &IDWriteTextFormat, name: &str, max_w: f32, max_h: f32) -> String {
        if self.fits_in(fmt, name, max_w, max_h) {
            return name.to_string();
        }
        let mut end = name.len();
        while end > 0 {
            let mut cut = end;
            while cut > 0 && !name[..cut].ends_with(' ') {
                cut -= 1;
            }
            if cut == 0 { break; }
            let cand = format!("{}…", name[..cut].trim_end());
            if self.fits_in(fmt, &cand, max_w, max_h) {
                return cand;
            }
            end = cut.saturating_sub(1);
        }
        let chars: Vec<char> = name.chars().collect();
        let mut n = chars.len();
        while n > 1 {
            n -= 1;
            let cand: String = chars[..n].iter().collect::<String>() + "…";
            if self.fits_in(fmt, &cand, max_w, max_h) {
                return cand;
            }
        }
        "…".to_string()
    }
}