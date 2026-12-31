use std::{fs, path::Path, time::Instant};

use windows::Win32::Graphics::Direct2D::{
    Common::{D2D1_COLOR_F, D2D_RECT_F},
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
};

use crate::{
    config::{ease_out_back_amt, ease_out_cubic, rgba, with_alpha, IC_CLOSE, IC_DELETE},
    gfx::{Painter, UiFonts},
};

pub const CONFIRM_W: f32 = 416.0;
pub const CONFIRM_H: f32 = 182.0;
const CONFIRM_TITLE_H: f32 = 34.0;
const CONFIRM_ANIM_SECS: f32 = 0.20;

#[derive(Clone, Copy, PartialEq)]
pub enum ConfirmHit {
    None,
    TitleBar,
    Close,
    Yes,
    No,
}

pub struct ConfirmLayout {
    pub win: D2D_RECT_F,
    pub title: D2D_RECT_F,
    pub close: D2D_RECT_F,
    pub yes_btn: D2D_RECT_F,
    pub no_btn: D2D_RECT_F,
}

impl ConfirmLayout {
    pub fn compute(win: D2D_RECT_F) -> Self {
        let title = D2D_RECT_F {
            left: win.left,
            top: win.top,
            right: win.right - 40.0,
            bottom: win.top + CONFIRM_TITLE_H,
        };
        let close = D2D_RECT_F {
            left: win.right - 36.0,
            top: win.top + 5.0,
            right: win.right - 8.0,
            bottom: win.top + CONFIRM_TITLE_H - 4.0,
        };
        let (btn_y, btn_h, btn_w) = (win.bottom - 42.0, 28.0, 88.0);
        let no_btn = D2D_RECT_F {
            left: win.right - 16.0 - btn_w,
            top: btn_y,
            right: win.right - 16.0,
            bottom: btn_y + btn_h,
        };
        let yes_btn = D2D_RECT_F {
            left: no_btn.left - 8.0 - btn_w,
            top: btn_y,
            right: no_btn.left - 8.0,
            bottom: btn_y + btn_h,
        };
        Self { win, title, close, yes_btn, no_btn }
    }
}

pub struct ConfirmDialog {
    pub paths: Vec<String>,
    pub title: String,
    pub message: String,
    pub detail: String,
    pub focused_yes: bool,
    pub pos: Option<(f32, f32)>,
    pub open_time: Instant,
}

fn in_rect(r: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

impl ConfirmDialog {
    pub fn delete_permanently(paths: Vec<String>) -> Self {
        let (title, message, detail) = if paths.len() == 1 {
            let p = Path::new(&paths[0]);
            let is_dir = p.is_dir();
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| paths[0].clone());
            (
                if is_dir { "Delete Folder" } else { "Delete File" }.to_string(),
                "Permanently delete this item?".to_string(),
                name,
            )
        } else {
            let first = paths
                .first()
                .and_then(|s| Path::new(s).file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let detail = if first.is_empty() {
                String::new()
            } else {
                format!("{first}, …")
            };
            (
                "Delete Multiple Items".to_string(),
                format!("Permanently delete {} items?", paths.len()),
                detail,
            )
        };

        Self {
            paths,
            title,
            message,
            detail,
            focused_yes: true,
            pos: None,
            open_time: Instant::now(),
        }
    }

    pub fn is_animating(&self) -> bool {
        self.open_time.elapsed().as_secs_f32() < CONFIRM_ANIM_SECS
    }

    pub fn window_rect(&self, win_w: f32, win_h: f32) -> D2D_RECT_F {
        let (l, t) = if let Some((px, py)) = self.pos {
            (
                px.clamp(8.0, (win_w - CONFIRM_W - 8.0).max(8.0)),
                py.clamp(8.0, (win_h - CONFIRM_H - 8.0).max(8.0)),
            )
        } else {
            (
                ((win_w - CONFIRM_W) * 0.5).max(8.0),
                ((win_h - CONFIRM_H) * 0.5).max(16.0),
            )
        };
        D2D_RECT_F {
            left: l,
            top: t,
            right: l + CONFIRM_W,
            bottom: t + CONFIRM_H,
        }
    }

    pub fn layout(&self, win_w: f32, win_h: f32) -> ConfirmLayout {
        ConfirmLayout::compute(self.window_rect(win_w, win_h))
    }

    pub fn hit_test(&self, win_w: f32, win_h: f32, x: f32, y: f32) -> ConfirmHit {
        let l = self.layout(win_w, win_h);
        if in_rect(l.close, x, y) { return ConfirmHit::Close; }
        if in_rect(l.yes_btn, x, y) { return ConfirmHit::Yes; }
        if in_rect(l.no_btn, x, y) { return ConfirmHit::No; }
        if in_rect(l.title, x, y) { return ConfirmHit::TitleBar; }
        ConfirmHit::None
    }
}

fn clear_readonly_recursive(path: &Path) {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.is_dir() && !meta.file_type().is_symlink() {
            if let Ok(entries) = fs::read_dir(path) {
                for entry in entries.flatten() {
                    clear_readonly_recursive(&entry.path());
                }
            }
        }
        let mut perms = meta.permissions();
        if perms.readonly() {
            perms.set_readonly(false);
            let _ = fs::set_permissions(path, perms);
        }
    }
}

pub fn delete_permanently_batch(paths: &[String]) -> usize {
    let mut deleted = 0usize;
    for s in paths {
        if s.len() <= 3 {
            continue;
        }
        let p = Path::new(s);
        let Ok(meta) = fs::symlink_metadata(p) else {
            continue;
        };
        clear_readonly_recursive(p);
        let ok = if meta.file_type().is_symlink() {
            fs::remove_dir(p).or_else(|_| fs::remove_file(p)).is_ok()
        } else if meta.is_dir() {
            fs::remove_dir_all(p).is_ok()
        } else {
            fs::remove_file(p).is_ok()
        };
        if ok {
            deleted += 1;
        }
    }
    deleted
}

#[allow(clippy::too_many_arguments)]
pub fn draw_confirm_dialog(
    p: &Painter,
    fonts: &UiFonts,
    dlg: &ConfirmDialog,
    hover: ConfirmHit,
    win_w: f32,
    win_h: f32,
    border: D2D1_COLOR_F,
    border_hi: D2D1_COLOR_F,
    divider: D2D1_COLOR_F,
    text_hi: D2D1_COLOR_F,
    text_mid: D2D1_COLOR_F,
    text_dim: D2D1_COLOR_F,
) {
    let l = dlg.layout(win_w, win_h);
    let raw = (dlg.open_time.elapsed().as_secs_f32() / CONFIRM_ANIM_SECS).clamp(0.0, 1.0);
    let b = ease_out_back_amt(raw, 1.25);
    let a = ease_out_cubic(raw);

    p.fill_rect(0.0, 0.0, win_w, win_h, rgba(0.0, 0.0, 0.0, 0.42 * a));

    let sc = 0.94 + 0.06 * b;
    let (cx, cy) = ((l.win.left + l.win.right) * 0.5, (l.win.top + l.win.bottom) * 0.5);
    let (hw, hh) = ((l.win.right - l.win.left) * 0.5 * sc, (l.win.bottom - l.win.top) * 0.5 * sc);
    let frame = D2D_RECT_F { left: cx - hw, top: cy - hh, right: cx + hw, bottom: cy + hh };
    let danger = rgba(0.95, 0.28, 0.28, 1.0);

    p.draw_rr(frame, 10.0, with_alpha(rgba(0.09, 0.095, 0.12, 0.98), a), with_alpha(border_hi, a));
    p.fill_rect(frame.left + 12.0, frame.top + 0.8, frame.right - 12.0, frame.top + 1.6, with_alpha(rgba(1.0, 1.0, 1.0, 0.22), a));

    unsafe { p.ctx.PushAxisAlignedClip(&frame, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); }

    p.text(
        &dlg.title,
        &fonts.small,
        D2D_RECT_F { left: l.win.left + 16.0, top: l.win.top, right: l.close.left - 8.0, bottom: l.win.top + CONFIRM_TITLE_H },
        with_alpha(text_hi, a),
    );
    if hover == ConfirmHit::Close {
        p.fill_rr(l.close, 5.0, with_alpha(rgba(0.84, 0.18, 0.16, 0.92), a));
    }
    p.text(IC_CLOSE, &fonts.icon_win, l.close, with_alpha(text_mid, a));
    p.fill_rect(l.win.left + 1.0, l.win.top + CONFIRM_TITLE_H, l.win.right - 1.0, l.win.top + CONFIRM_TITLE_H + 1.0, with_alpha(divider, a));

    let badge = D2D_RECT_F { left: l.win.left + 20.0, top: l.win.top + 56.0, right: l.win.left + 62.0, bottom: l.win.top + 98.0 };
    p.draw_rr(badge, 10.0, with_alpha(rgba(danger.r, danger.g, danger.b, 0.16), a), with_alpha(rgba(danger.r, danger.g, danger.b, 0.45), a));
    p.text(IC_DELETE, &fonts.icon_md, badge, with_alpha(danger, a));

    p.text(
        &dlg.message,
        &fonts.title,
        D2D_RECT_F { left: l.win.left + 78.0, top: l.win.top + 54.0, right: l.win.right - 18.0, bottom: l.win.top + 79.0 },
        with_alpha(text_hi, a),
    );
    if !dlg.detail.is_empty() {
        p.text(
            &dlg.detail,
            &fonts.small,
            D2D_RECT_F { left: l.win.left + 78.0, top: l.win.top + 79.0, right: l.win.right - 18.0, bottom: l.win.top + 100.0 },
            with_alpha(text_dim, a),
        );
    }
    p.text(
        "This action bypasses the Recycle Bin.",
        &fonts.small,
        D2D_RECT_F { left: l.win.left + 78.0, top: l.win.top + 102.0, right: l.win.right - 18.0, bottom: l.win.top + 122.0 },
        with_alpha(rgba(danger.r, danger.g, danger.b, 0.85), a),
    );

    p.fill_rect(l.win.left + 1.0, l.win.bottom - 54.0, l.win.right - 1.0, l.win.bottom - 53.0, with_alpha(divider, a));

    let yes_fill = if hover == ConfirmHit::Yes {
        rgba(danger.r, danger.g, danger.b, 0.36)
    } else if dlg.focused_yes {
        rgba(danger.r, danger.g, danger.b, 0.26)
    } else {
        rgba(danger.r, danger.g, danger.b, 0.16)
    };
    let yes_brd = if dlg.focused_yes || hover == ConfirmHit::Yes { danger } else { rgba(danger.r, danger.g, danger.b, 0.45) };
    p.draw_rr(l.yes_btn, 6.0, with_alpha(yes_fill, a), with_alpha(yes_brd, a));
    p.text("Delete", &fonts.center_small, l.yes_btn, with_alpha(text_hi, a));

    let no_fill = if hover == ConfirmHit::No {
        rgba(1.0, 1.0, 1.0, 0.16)
    } else if !dlg.focused_yes {
        rgba(1.0, 1.0, 1.0, 0.11)
    } else {
        rgba(1.0, 1.0, 1.0, 0.06)
    };
    let no_brd = if !dlg.focused_yes { border_hi } else { border };
    p.draw_rr(l.no_btn, 6.0, with_alpha(no_fill, a), with_alpha(no_brd, a));
    p.text("Cancel", &fonts.center_small, l.no_btn, with_alpha(text_hi, a));

    unsafe { p.ctx.PopAxisAlignedClip(); }
}