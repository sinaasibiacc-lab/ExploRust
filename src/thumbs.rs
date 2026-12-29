use std::{
    collections::{HashSet, VecDeque},
    ffi::c_void,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex, OnceLock,
    },
    thread,
};

use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{HWND, LPARAM, SIZE, WPARAM},
        Graphics::Gdi::{
            DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO,
            BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
        },
        System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED},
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

#[derive(Clone, Hash, PartialEq, Eq)]
pub struct ThumbKey {
    pub path: String,
    pub size: u32,
    pub icon_only: bool,
}

pub struct RawThumb {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
}

struct Job {
    hwnd_raw: isize,
    key: ThumbKey,
    is_audio: bool,
    /// مسیر واقعی که تصویر از آن گرفته می‌شود (اگر خالی باشد key.path)
    src: String,
}

struct WorkerState {
    queue: Mutex<VecDeque<Job>>,
    cv: Condvar,
    pending: Mutex<HashSet<ThumbKey>>,
    results: Mutex<Vec<(ThumbKey, Option<RawThumb>)>>,
    notify_scheduled: AtomicBool,
}

static STATE: OnceLock<Arc<WorkerState>> = OnceLock::new();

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

fn ensure_workers() -> Arc<WorkerState> {
    STATE
        .get_or_init(|| {
            let st = Arc::new(WorkerState {
                queue: Mutex::new(VecDeque::new()),
                cv: Condvar::new(),
                pending: Mutex::new(HashSet::new()),
                results: Mutex::new(Vec::new()),
                notify_scheduled: AtomicBool::new(false),
            });

            for _ in 0..2 {
                let s = Arc::clone(&st);
                thread::spawn(move || unsafe {
                    let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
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
                                q = match s.cv.wait(q) {
                                    Ok(g) => g,
                                    Err(_) => return,
                                };
                            }
                        };

                        let src = if job.src.is_empty() { job.key.path.clone() } else { job.src.clone() };
                        let img = extract_shell_image(&src, job.key.size, job.key.icon_only, job.is_audio);
                        if let Ok(mut pend) = s.pending.lock() {
                            pend.remove(&job.key);
                        }
                        if let Ok(mut res) = s.results.lock() {
                            res.push((job.key, img));
                        }
                        if !s.notify_scheduled.swap(true, Ordering::AcqRel) {
                            let _ = PostMessageW(Some(HWND(job.hwnd_raw as _)), WM_THUMB_READY, WPARAM(0), LPARAM(0));
                        }
                    }
                    let _ = CoUninitialize();
                });
            }
            st
        })
        .clone()
}

pub fn request(hwnd: HWND, path: &str, size: u32, icon_only: bool, is_audio: bool) {
    request_as(hwnd, path, path, size, icon_only, is_audio)
}

/// مثل request ولی کلید کش جداست از مسیر واقعی (برای آیکون‌های منوی New)
pub fn request_as(hwnd: HWND, key_path: &str, src_path: &str, size: u32, icon_only: bool, is_audio: bool) {
    let key = ThumbKey { path: key_path.to_string(), size, icon_only };
    let src = src_path.to_string();
    let st = ensure_workers();
    if let Ok(mut pend) = st.pending.lock() {
        if !pend.insert(key.clone()) {
            return;
        }
    }
    if let Ok(mut q) = st.queue.lock() {
        q.push_back(Job { hwnd_raw: hwnd.0 as isize, key, is_audio, src });
        while q.len() > 220 {
            if let Some(old) = q.pop_front() {
                if let Ok(mut pend) = st.pending.lock() {
                    pend.remove(&old.key);
                }
            }
        }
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

unsafe fn extract_shell_image(path: &str, target_size: u32, icon_only: bool, is_audio: bool) -> Option<RawThumb> {
    let mut wide: Vec<u16> = path.encode_utf16().collect();
    wide.push(0);

    unsafe {
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;
        let sz = SIZE { cx: target_size as i32, cy: target_size as i32 };

        let hbmp: HBITMAP = if icon_only {
            factory.GetImage(sz, SIIGBF_ICONONLY | SIIGBF_RESIZETOFIT).ok()?
        } else if is_audio {
            match factory.GetImage(sz, SIIGBF_THUMBNAILONLY | SIIGBF_RESIZETOFIT | SIIGBF_BIGGERSIZEOK) {
                Ok(b) => b,
                Err(_) => factory.GetImage(sz, SIIGBF_ICONONLY | SIIGBF_RESIZETOFIT).ok()?,
            }
        } else {
            factory.GetImage(sz, SIIGBF_RESIZETOFIT | SIIGBF_BIGGERSIZEOK).ok()?
        };

        let raw = hbitmap_to_bgra(hbmp);
        let _ = DeleteObject(hbmp.into());
        raw
    }
}

unsafe fn hbitmap_to_bgra(hbmp: HBITMAP) -> Option<RawThumb> {
    let mut bm = BITMAP::default();
    let (w, h, mut pixels) = unsafe {
        if GetObjectW(hbmp.into(), size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut c_void)) == 0 {
            return None;
        }
        let w = bm.bmWidth.max(0) as u32;
        let h = bm.bmHeight.max(0) as u32;
        if w == 0 || h == 0 || w > 1024 || h > 1024 {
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
        let is_straight = pixels.chunks_exact(4).any(|px| px[0] > px[3] || px[1] > px[3] || px[2] > px[3]);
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

    Some(RawThumb { w, h, bgra: pixels })
}