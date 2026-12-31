use std::{
    collections::{HashSet, VecDeque},
    ffi::c_void,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Condvar, Mutex, OnceLock,
    },
    thread,
    time::{Duration, Instant},
};

use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{HWND, LPARAM, SIZE, WPARAM},
        Graphics::Gdi::{
            DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO,
            BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
        },
        System::Com::{
            CoFreeUnusedLibraries, CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED,
        },
        UI::{
            Shell::{
                IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK,
                SIIGBF_ICONONLY, SIIGBF_RESIZETOFIT, SIIGBF_THUMBNAILONLY,
            },
            WindowsAndMessaging::PostMessageW,
        },
    },
};

pub const WM_THUMB_READY: u32 = 0x8000 + 3;

const MAX_QUEUE: usize = 48;
const MAX_RESULTS: usize = 48;
const MAX_READBACK_DIM: u32 = 512;
const TRIM_IDLE_SECS: u64 = 4;

#[derive(Clone, Hash, PartialEq, Eq)]
pub struct ThumbKey {
    pub path: String,
    pub size: u32,
    pub icon_only: bool,
}


#[derive(Clone)]
pub struct RawThumb {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
}

struct Job {
    hwnd_raw: isize,
    generation: u64,
    key: ThumbKey,
    is_audio: bool,
    src: String,
}

struct WorkerState {
    generation: AtomicU64,
    queue: Mutex<VecDeque<Job>>,
    cv: Condvar,
    pending: Mutex<HashSet<ThumbKey>>,
    results: Mutex<Vec<(ThumbKey, Option<RawThumb>)>>,
    notify_scheduled: AtomicBool,
}

static STATE: OnceLock<Arc<WorkerState>> = OnceLock::new();

#[inline]
fn is_persistent_key(key: &ThumbKey) -> bool {
    key.path.starts_with("__newicon__") || key.path.starts_with("__appicon__")
}

pub fn is_audio_ext(ext: &str) -> bool {
    matches!(ext, "MP3" | "FLAC" | "WAV" | "M4A" | "OGG" | "AAC" | "WMA" | "OPUS" | "ALAC")
}

pub fn is_visual_ext(ext: &str) -> bool {
    matches!(
        ext,
        "PNG" | "JPG" | "JPEG" | "WEBP" | "BMP" | "GIF" | "TIFF" | "ICO"
            | "MP4" | "MKV" | "MOV" | "AVI" | "WMV" | "WEBM" | "M4V" | "FLV" | "PSD"
    )
}

pub fn is_unique_icon_ext(ext: &str) -> bool {
    matches!(ext, "EXE" | "LNK" | "URL" | "ICO" | "CUR" | "ANI" | "MSI" | "SCR" | "APPX" | "MSIX")
}

fn ensure_workers() -> Arc<WorkerState> {
    STATE
        .get_or_init(|| {
            let st = Arc::new(WorkerState {
                generation: AtomicU64::new(1),
                queue: Mutex::new(VecDeque::new()),
                cv: Condvar::new(),
                pending: Mutex::new(HashSet::new()),
                results: Mutex::new(Vec::new()),
                notify_scheduled: AtomicBool::new(false),
            });

            let s = Arc::clone(&st);
            thread::spawn(move || unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                let mut jobs_since_trim = 0u32;
                let mut last_trim = Instant::now();

                loop {
                    let job = {
                        let mut q = match s.queue.lock() {
                            Ok(g) => g,
                            Err(_) => break,
                        };
                        loop {
                            if let Some(j) = q.pop_front() {
                                break j;
                            }
                            if jobs_since_trim > 0 {
                                let res = match s.cv.wait_timeout(q, Duration::from_secs(TRIM_IDLE_SECS)) {
                                    Ok(r) => r,
                                    Err(_) => {
                                        CoUninitialize();
                                        return;
                                    }
                                };
                                q = res.0;
                                if q.is_empty() && res.1.timed_out() {
                                    drop(q);
                                    CoFreeUnusedLibraries();
                                    jobs_since_trim = 0;
                                    last_trim = Instant::now();
                                    q = match s.queue.lock() {
                                        Ok(g) => g,
                                        Err(_) => {
                                            CoUninitialize();
                                            return;
                                        }
                                    };
                                }
                            } else {
                                q = match s.cv.wait(q) {
                                    Ok(g) => g,
                                    Err(_) => {
                                        CoUninitialize();
                                        return;
                                    }
                                };
                            }
                        }
                    };

                    let persistent = is_persistent_key(&job.key);
                    if !persistent && s.generation.load(Ordering::Acquire) != job.generation {
                        if let Ok(mut pend) = s.pending.lock() {
                            pend.remove(&job.key);
                        }
                        continue;
                    }

                    let src = if job.src.is_empty() {
                        job.key.path.as_str()
                    } else {
                        job.src.as_str()
                    };
                    let img = extract_shell_image(src, job.key.size, job.key.icon_only, job.is_audio);
                    jobs_since_trim = jobs_since_trim.saturating_add(1);

                    if let Ok(mut pend) = s.pending.lock() {
                        pend.remove(&job.key);
                    }

                    if persistent || s.generation.load(Ordering::Acquire) == job.generation {
                        if let Ok(mut res) = s.results.lock() {
                            if res.len() >= MAX_RESULTS {
                                if let Some(pos) = res.iter().position(|(k, _)| !is_persistent_key(k)) {
                                    res.remove(pos);
                                }
                            }
                            res.push((job.key, img));
                        }
                        if !s.notify_scheduled.swap(true, Ordering::AcqRel) {
                            let _ = PostMessageW(
                                Some(HWND(job.hwnd_raw as _)),
                                WM_THUMB_READY,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                    }

                    if jobs_since_trim >= 32 && last_trim.elapsed() >= Duration::from_secs(TRIM_IDLE_SECS) {
                        CoFreeUnusedLibraries();
                        jobs_since_trim = 0;
                        last_trim = Instant::now();
                    }
                }
                CoUninitialize();
            });
            st
        })
        .clone()
}

pub fn cancel_stale() {
    let Some(st) = STATE.get() else { return };
    st.generation.fetch_add(1, Ordering::AcqRel);

    let mut dropped = Vec::new();
    if let Ok(mut q) = st.queue.lock() {
        let mut kept = VecDeque::with_capacity(q.len().min(16));
        while let Some(job) = q.pop_front() {
            if is_persistent_key(&job.key) {
                kept.push_back(job);
            } else {
                dropped.push(job.key);
            }
        }
        *q = kept;
    }
    if !dropped.is_empty() {
        if let Ok(mut pend) = st.pending.lock() {
            for k in &dropped {
                pend.remove(k);
            }
        }
    }
    if let Ok(mut res) = st.results.lock() {
        res.retain(|(k, _)| is_persistent_key(k));
    }
}

pub fn request(hwnd: HWND, path: &str, size: u32, icon_only: bool, is_audio: bool) {
    request_as(hwnd, path, path, size, icon_only, is_audio)
}

pub fn request_as(hwnd: HWND, key_path: &str, src_path: &str, size: u32, icon_only: bool, is_audio: bool) {
    if key_path.is_empty() || src_path.is_empty() {
        return;
    }
    let key = ThumbKey {
        path: key_path.to_string(),
        size,
        icon_only,
    };
    let src = src_path.to_string();
    let st = ensure_workers();
    let generation = st.generation.load(Ordering::Acquire);

    if let Ok(mut pend) = st.pending.lock() {
        if !pend.insert(key.clone()) {
            return;
        }
    }
    if let Ok(mut q) = st.queue.lock() {
        while q.len() >= MAX_QUEUE {
            let pos = q.iter().position(|j| !is_persistent_key(&j.key)).unwrap_or(0);
            if let Some(old) = q.remove(pos) {
                if let Ok(mut pend) = st.pending.lock() {
                    pend.remove(&old.key);
                }
            }
        }
        q.push_back(Job {
            hwnd_raw: hwnd.0 as isize,
            generation,
            key,
            is_audio,
            src,
        });
        st.cv.notify_one();
    }
}

pub fn drain_ready() -> Vec<(ThumbKey, Option<RawThumb>)> {
    let Some(st) = STATE.get() else { return Vec::new() };
    st.notify_scheduled.store(false, Ordering::Release);
    st.results
        .lock()
        .map(|mut g| std::mem::take(&mut *g))
        .unwrap_or_default()
}

/// کوچک‌سازی دقیق (Area / Box filter) تا تصاویر بزرگِ برگشتی از Shell حافظه GPU را پر نکنند.
fn downscale_bgra(src: &[u8], sw: u32, sh: u32, max_dim: u32) -> RawThumb {
    let scale = (max_dim as f32 / sw.max(sh) as f32).min(1.0);
    let dw = ((sw as f32 * scale).round() as u32).max(1);
    let dh = ((sh as f32 * scale).round() as u32).max(1);
    let mut dst = vec![0u8; (dw * dh * 4) as usize];

    let x_ratio = sw as f32 / dw as f32;
    let y_ratio = sh as f32 / dh as f32;

    for y in 0..dh {
        let sy0 = (y as f32 * y_ratio).floor() as u32;
        let sy1 = (((y + 1) as f32 * y_ratio).ceil() as u32).clamp(sy0 + 1, sh);
        for x in 0..dw {
            let sx0 = (x as f32 * x_ratio).floor() as u32;
            let sx1 = (((x + 1) as f32 * x_ratio).ceil() as u32).clamp(sx0 + 1, sw);

            let (mut b_sum, mut g_sum, mut r_sum, mut a_sum, mut cnt) = (0u32, 0u32, 0u32, 0u32, 0u32);
            for sy in sy0..sy1 {
                let row_off = (sy * sw) as usize;
                for sx in sx0..sx1 {
                    let i = (row_off + sx as usize) * 4;
                    b_sum += src[i] as u32;
                    g_sum += src[i + 1] as u32;
                    r_sum += src[i + 2] as u32;
                    a_sum += src[i + 3] as u32;
                    cnt += 1;
                }
            }
            let di = ((y * dw + x) * 4) as usize;
            let half = cnt / 2;
            dst[di] = ((b_sum + half) / cnt) as u8;
            dst[di + 1] = ((g_sum + half) / cnt) as u8;
            dst[di + 2] = ((r_sum + half) / cnt) as u8;
            dst[di + 3] = ((a_sum + half) / cnt) as u8;
        }
    }

    RawThumb { w: dw, h: dh, bgra: dst }
}

unsafe fn extract_shell_image(path: &str, target_size: u32, icon_only: bool, is_audio: bool) -> Option<RawThumb> {
    let mut wide: Vec<u16> = path.encode_utf16().collect();
    wide.push(0);

    unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;
        let sz = SIZE { cx: target_size as i32, cy: target_size as i32 };

        let hbmp: HBITMAP = if icon_only {
            factory.GetImage(sz, SIIGBF_ICONONLY | SIIGBF_RESIZETOFIT | SIIGBF_BIGGERSIZEOK).ok()?
        } else if is_audio {
            match factory.GetImage(sz, SIIGBF_THUMBNAILONLY | SIIGBF_RESIZETOFIT | SIIGBF_BIGGERSIZEOK) {
                Ok(b) => b,
                Err(_) => factory.GetImage(sz, SIIGBF_ICONONLY | SIIGBF_RESIZETOFIT | SIIGBF_BIGGERSIZEOK).ok()?,
            }
        } else {
            factory.GetImage(sz, SIIGBF_RESIZETOFIT | SIIGBF_BIGGERSIZEOK).ok()?
        };

        let raw = hbitmap_to_bgra(hbmp, target_size);
        let _ = DeleteObject(hbmp.into());
        raw
    }
}

unsafe fn hbitmap_to_bgra(hbmp: HBITMAP, target_size: u32) -> Option<RawThumb> {
    let mut bm = BITMAP::default();
    let (w, h, mut pixels) = unsafe {
        if GetObjectW(hbmp.into(), size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut c_void)) == 0 {
            return None;
        }
        let w = bm.bmWidth.max(0) as u32;
        let h = bm.bmHeight.max(0) as u32;
        if w == 0 || h == 0 || w > MAX_READBACK_DIM || h > MAX_READBACK_DIM {
            return None;
        }

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut pixels = vec![0u8; (w * h * 4) as usize];
        let hdc = GetDC(None);
        let rows = GetDIBits(
            hdc,
            hbmp,
            0,
            h,
            Some(pixels.as_mut_ptr() as *mut c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, hdc);
        if rows == 0 {
            return None;
        }
        (w, h, pixels)
    };

    let all_zero_alpha = pixels.chunks_exact(4).all(|px| px[3] == 0);
    if all_zero_alpha {
        for px in pixels.chunks_exact_mut(4) {
            px[3] = 255;
        }
    } else {
        let is_straight = pixels
            .chunks_exact(4)
            .any(|px| px[0] > px[3] || px[1] > px[3] || px[2] > px[3]);
        if is_straight {
            for px in pixels.chunks_exact_mut(4) {
                let a = px[3] as u32;
                if a < 255 {
                    px[0] = ((px[0] as u32 * a + 127) / 255) as u8;
                    px[1] = ((px[1] as u32 * a + 127) / 255) as u8;
                    px[2] = ((px[2] as u32 * a + 127) / 255) as u8;
                }
            }
        }
    }

    let max_dim = target_size.max(16);
    if w > max_dim || h > max_dim {
        Some(downscale_bgra(&pixels, w, h, max_dim))
    } else {
        Some(RawThumb { w, h, bgra: pixels })
    }
}