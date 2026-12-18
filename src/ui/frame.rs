//! A 320×170 RGB565 canvas with embedded-graphics drawing and text helpers.

use embedded_graphics::mono_font::{iso_8859_1, MonoFont, MonoTextStyle, MonoTextStyleBuilder};
use embedded_graphics::pixelcolor::{Rgb565, RgbColor};
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{PrimitiveStyle, Rectangle};
use embedded_graphics::text::{Baseline, Text};

pub const W: u32 = 320;
pub const H: u32 = 170;

pub const fn rgb(c: u32) -> Rgb565 {
    let (r, g, b) = ((c >> 16) as u8, (c >> 8) as u8, c as u8);
    Rgb565::new(r >> 3, g >> 2, b >> 3)
}

pub mod color {
    use super::rgb;
    use embedded_graphics::pixelcolor::Rgb565;
    pub const BG: Rgb565 = rgb(0x11151a);
    pub const PANEL: Rgb565 = rgb(0x1c232b);
    pub const FG: Rgb565 = rgb(0xe6e9ec);
    pub const DIM: Rgb565 = rgb(0x8a949e);
    pub const ACCENT: Rgb565 = rgb(0x3daee9);
    pub const SEL: Rgb565 = rgb(0x1e4a66);
    pub const OK: Rgb565 = rgb(0x27ae60);
    pub const WARN: Rgb565 = rgb(0xf67400);
    pub const BAD: Rgb565 = rgb(0xda4453);
    pub const BUBBLE_OUT: Rgb565 = rgb(0x1e5a80);
    pub const BUBBLE_IN: Rgb565 = rgb(0x2a323b);
}

pub const FONT: &MonoFont = &iso_8859_1::FONT_6X13;
pub const BOLD: &MonoFont = &iso_8859_1::FONT_6X13_BOLD;
pub const SMALL: &MonoFont = &iso_8859_1::FONT_6X10;
pub const CW: i32 = 6;
pub const LINE: i32 = 13;

#[derive(Clone)]
pub struct Frame {
    pub w: u32,
    pub h: u32,
    pub px: Vec<Rgb565>,
}

impl Frame {
    pub fn new(w: u32, h: u32) -> Self {
        Frame { w, h, px: vec![color::BG; (w * h) as usize] }
    }

    pub fn clear_to(&mut self, c: Rgb565) {
        self.px.fill(c);
    }

    pub fn fill(&mut self, x: i32, y: i32, w: u32, h: u32, c: Rgb565) {
        let _ = Rectangle::new(Point::new(x, y), Size::new(w, h)).into_styled(PrimitiveStyle::with_fill(c)).draw(self);
    }

    pub fn outline(&mut self, x: i32, y: i32, w: u32, h: u32, c: Rgb565) {
        let _ = Rectangle::new(Point::new(x, y), Size::new(w, h)).into_styled(PrimitiveStyle::with_stroke(c, 1)).draw(self);
    }

    /// Draw text with its top-left at (x, y). Returns the x after the text.
    pub fn text(&mut self, x: i32, y: i32, s: &str, font: &MonoFont, c: Rgb565) -> i32 {
        let style: MonoTextStyle<Rgb565> = MonoTextStyleBuilder::new().font(font).text_color(c).build();
        let s = latin1(s);
        Text::with_baseline(&s, Point::new(x, y), style, Baseline::Top).draw(self).map(|p| p.x).unwrap_or(x)
    }

    /// Text clipped to `max_chars`, with an ellipsis when cut.
    pub fn text_fit(&mut self, x: i32, y: i32, s: &str, max_chars: usize, font: &MonoFont, c: Rgb565) -> i32 {
        self.text(x, y, &ellipsize(s, max_chars), font, c)
    }

    pub fn text_right(&mut self, right: i32, y: i32, s: &str, font: &MonoFont, c: Rgb565) {
        let w = s.chars().count() as i32 * font.character_size.width as i32;
        self.text(right - w, y, s, font, c);
    }

    #[cfg_attr(not(feature = "sim"), allow(dead_code))]
    pub fn region(&self, x: u32, y: u32, w: u32, h: u32) -> Frame {
        let mut out = Frame::new(w, h);
        for row in 0..h.min(self.h.saturating_sub(y)) {
            for col in 0..w.min(self.w.saturating_sub(x)) {
                out.px[(row * w + col) as usize] = self.px[((y + row) * self.w + x + col) as usize];
            }
        }
        out
    }
}

impl OriginDimensions for Frame {
    fn size(&self) -> Size {
        Size::new(self.w, self.h)
    }
}

impl DrawTarget for Frame {
    type Color = Rgb565;
    type Error = core::convert::Infallible;

    fn draw_iter<I: IntoIterator<Item = Pixel<Rgb565>>>(&mut self, pixels: I) -> Result<(), Self::Error> {
        for Pixel(p, c) in pixels {
            if p.x >= 0 && p.y >= 0 && (p.x as u32) < self.w && (p.y as u32) < self.h {
                self.px[(p.y as u32 * self.w + p.x as u32) as usize] = c;
            }
        }
        Ok(())
    }

    fn fill_solid(&mut self, area: &Rectangle, color: Rgb565) -> Result<(), Self::Error> {
        let a = area.intersection(&self.bounding_box());
        if let Some(br) = a.bottom_right() {
            for y in a.top_left.y..=br.y {
                let row = (y as u32 * self.w) as usize;
                self.px[row + a.top_left.x as usize..=row + br.x as usize].fill(color);
            }
        }
        Ok(())
    }
}

pub fn to_rgb888(c: Rgb565) -> u32 {
    let (r, g, b) = (c.r() as u32, c.g() as u32, c.b() as u32);
    ((r << 3 | r >> 2) << 16) | ((g << 2 | g >> 4) << 8) | (b << 3 | b >> 2)
}

/// Map common typographic characters to Latin-1 so they don't render as '?'.
pub fn latin1(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\u{2018}' | '\u{2019}' | '\u{201A}' => '\'',
            '\u{201C}' | '\u{201D}' | '\u{201E}' => '"',
            '\u{2013}' | '\u{2014}' | '\u{2212}' => '-',
            '\u{2026}' => '~',
            '\u{00A0}' | '\u{2009}' | '\u{202F}' => ' ',
            '\u{2022}' => '\u{B7}',
            c if (c as u32) < 0x100 => c,
            _ => '?',
        })
        .collect()
}

pub fn ellipsize(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('~');
    out
}

/// Word-wrap into lines of at most `width` characters.
pub fn wrap(s: &str, width: usize) -> Vec<String> {
    let mut lines = vec![];
    for para in s.split('\n') {
        let mut line = String::new();
        for word in para.split(' ') {
            let mut word = word.to_string();
            // Hard-break words longer than a line.
            while word.chars().count() > width {
                if !line.is_empty() {
                    lines.push(std::mem::take(&mut line));
                }
                let head: String = word.chars().take(width).collect();
                word = word.chars().skip(width).collect();
                lines.push(head);
            }
            let need = line.chars().count() + word.chars().count() + usize::from(!line.is_empty());
            if need > width && !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(&word);
        }
        lines.push(line);
    }
    lines
}

/// Local time helpers (the device's timezone via libc).
pub fn local_tm(ms: i64) -> libc::tm {
    let t: libc::time_t = (ms / 1000) as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&t, &mut tm) };
    tm
}

pub fn clock(ms: i64) -> String {
    let tm = local_tm(ms);
    format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
}

/// "14:05" for today, otherwise "12/31".
pub fn short_date(ms: i64) -> String {
    let (t, now) = (local_tm(ms), local_tm(crate::proto::packet::now_ms()));
    if t.tm_year == now.tm_year && t.tm_yday == now.tm_yday {
        clock(ms)
    } else {
        format!("{:02}/{:02}", t.tm_mon + 1, t.tm_mday)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_words() {
        assert_eq!(wrap("hello world foo", 11), vec!["hello world", "foo"]);
        assert_eq!(wrap("abcdefghij", 4), vec!["abcd", "efgh", "ij"]);
        assert_eq!(wrap("a\nb", 10), vec!["a", "b"]);
    }

    #[test]
    fn color_roundtrip() {
        assert_eq!(to_rgb888(rgb(0xffffff)), 0xffffff);
        assert_eq!(to_rgb888(rgb(0)), 0);
    }

    #[test]
    fn latin1_mapping() {
        assert_eq!(latin1("it\u{2019}s \u{1F600}"), "it's ?");
    }
}
