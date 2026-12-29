use std::time::Instant;

use windows::Win32::Graphics::{
    Direct2D::{Common::{D2D1_COLOR_F, D2D_RECT_F}, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE},
    DirectWrite::IDWriteTextFormat,
};

use crate::{
    config::{rgba, with_alpha},
    gfx::{Painter, UiFonts},
};

pub fn char_len(s: &str) -> usize {
    s.chars().count()
}

pub fn char_to_byte(s: &str, char_idx: usize) -> usize {
    s.char_indices().nth(char_idx).map(|(b, _)| b).unwrap_or(s.len())
}

pub fn caret_index_from_x(fonts: &UiFonts, fmt: &IDWriteTextFormat, text: &str, rel_x: f32) -> usize {
    if rel_x <= 0.0 || text.is_empty() {
        return 0;
    }
    let total = char_len(text);
    let mut prev_w = 0.0f32;
    for i in 1..=total {
        let byte_end = char_to_byte(text, i);
        let w = fonts.measure_width(fmt, &text[..byte_end]);
        if rel_x <= (prev_w + w) * 0.5 {
            return i - 1;
        }
        prev_w = w;
    }
    total
}

pub fn is_valid_filename_char(ch: char) -> bool {
    !ch.is_control() && !matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
}

pub struct TextInput {
    pub text: String,
    pub caret: usize,
    pub select_all: bool,
    pub scroll_x: f32,
    pub focused: bool,
    pub blink: Instant,
}

impl TextInput {
    pub fn new(initial: String) -> Self {
        let caret = char_len(&initial);
        Self {
            text: initial,
            caret,
            select_all: false,
            scroll_x: 0.0,
            focused: false,
            blink: Instant::now(),
        }
    }

    pub fn set_text(&mut self, s: String) {
        self.caret = char_len(&s);
        self.text = s;
        self.select_all = false;
        self.scroll_x = 0.0;
        self.blink = Instant::now();
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.caret = 0;
        self.select_all = false;
        self.scroll_x = 0.0;
        self.blink = Instant::now();
    }

    pub fn focus_select_all(&mut self) {
        self.focused = true;
        self.select_all = true;
        self.caret = char_len(&self.text);
        self.blink = Instant::now();
    }

    pub fn focus_at_x(&mut self, fonts: &UiFonts, fmt: &IDWriteTextFormat, rel_x: f32) {
        self.caret = caret_index_from_x(fonts, fmt, &self.text, rel_x + self.scroll_x);
        self.focused = true;
        self.select_all = false;
        self.blink = Instant::now();
    }

    pub fn blur(&mut self) {
        self.focused = false;
        self.select_all = false;
    }

    pub fn select_all_text(&mut self) {
        self.select_all = true;
        self.caret = char_len(&self.text);
        self.blink = Instant::now();
    }

    pub fn insert_char(&mut self, ch: char, filename_mode: bool) -> bool {
        if filename_mode && !is_valid_filename_char(ch) {
            return false;
        }
        if ch.is_control() {
            return false;
        }
        if self.select_all {
            self.text.clear();
            self.caret = 0;
            self.scroll_x = 0.0;
            self.select_all = false;
        }
        let b = char_to_byte(&self.text, self.caret.min(char_len(&self.text)));
        self.text.insert(b, ch);
        self.caret = (self.caret + 1).min(char_len(&self.text));
        self.blink = Instant::now();
        true
    }

    pub fn move_left(&mut self) {
        if self.select_all {
            self.select_all = false;
            self.caret = 0;
        } else {
            self.caret = self.caret.saturating_sub(1);
        }
        self.blink = Instant::now();
    }

    pub fn move_right(&mut self) {
        let len = char_len(&self.text);
        if self.select_all {
            self.select_all = false;
            self.caret = len;
        } else {
            self.caret = (self.caret + 1).min(len);
        }
        self.blink = Instant::now();
    }

    pub fn move_home(&mut self) {
        self.select_all = false;
        self.caret = 0;
        self.blink = Instant::now();
    }

    pub fn move_end(&mut self) {
        self.select_all = false;
        self.caret = char_len(&self.text);
        self.blink = Instant::now();
    }

    pub fn backspace(&mut self) -> bool {
        self.blink = Instant::now();
        if self.select_all {
            let had = !self.text.is_empty();
            self.clear();
            return had;
        }
        if self.caret == 0 {
            return false;
        }
        let prev = self.caret - 1;
        let b0 = char_to_byte(&self.text, prev);
        let b1 = char_to_byte(&self.text, self.caret);
        self.text.replace_range(b0..b1, "");
        self.caret = prev;
        true
    }

    pub fn delete(&mut self) -> bool {
        self.blink = Instant::now();
        if self.select_all {
            let had = !self.text.is_empty();
            self.clear();
            return had;
        }
        let len = char_len(&self.text);
        if self.caret >= len {
            return false;
        }
        let b0 = char_to_byte(&self.text, self.caret);
        let b1 = char_to_byte(&self.text, self.caret + 1);
        self.text.replace_range(b0..b1, "");
        true
    }

    pub fn draw(
        &mut self,
        p: &Painter,
        fonts: &UiFonts,
        fmt: &IDWriteTextFormat,
        text_rect: D2D_RECT_F,
        text_color: D2D1_COLOR_F,
        alpha: f32,
    ) {
        unsafe {
            p.ctx.PushAxisAlignedClip(&text_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
        if self.focused {
            self.caret = self.caret.min(char_len(&self.text));
            let caret_byte = char_to_byte(&self.text, self.caret);
            let caret_px = fonts.measure_width(fmt, &self.text[..caret_byte]);
            let view_w = (text_rect.right - text_rect.left - 3.0).max(10.0);

            if caret_px - self.scroll_x > view_w {
                self.scroll_x = caret_px - view_w;
            }
            if caret_px - self.scroll_x < 0.0 {
                self.scroll_x = caret_px;
            }
            self.scroll_x = self.scroll_x.max(0.0);

            let draw_r = D2D_RECT_F {
                left: text_rect.left - self.scroll_x,
                top: text_rect.top,
                right: text_rect.left - self.scroll_x + 4000.0,
                bottom: text_rect.bottom,
            };

            if self.select_all && !self.text.is_empty() {
                let tw = fonts.measure_width(fmt, &self.text);
                p.fill_rr(
                    D2D_RECT_F {
                        left: draw_r.left - 1.5,
                        top: text_rect.top + 5.0,
                        right: draw_r.left + tw + 2.0,
                        bottom: text_rect.bottom - 5.0,
                    },
                    2.0,
                    with_alpha(rgba(0.0, 0.47, 0.84, 0.92), alpha),
                );
                p.text(&self.text, fmt, draw_r, with_alpha(text_color, alpha));
            } else {
                p.text(&self.text, fmt, draw_r, with_alpha(text_color, alpha));
                if (self.blink.elapsed().as_millis() % 1060) < 530 {
                    let cx = draw_r.left + caret_px;
                    p.fill_rect(
                        cx,
                        text_rect.top + 6.0,
                        cx + 1.5,
                        text_rect.bottom - 6.0,
                        with_alpha(text_color, alpha),
                    );
                }
            }
        } else {
            p.text(&self.text, fmt, text_rect, with_alpha(text_color, alpha));
        }
        unsafe {
            p.ctx.PopAxisAlignedClip();
        }
    }
}