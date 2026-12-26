//! Compact Batched Display-List Encoder & Interpreter (`Op::GfxSubmit`).
//!
//! Enables KRX apps to record an entire frame of draw operations into a small
//! stack buffer (`[u8; 256..512]`) and execute them in **1 `kern_call`** instead
//! of 30–50 per-primitive syscalls.

use crate::fonts::mumatrix_regular::FONT as MUMATRIX;
use crate::fonts::tomthumb::FONT as TOMTHUMB;
use crate::{Canvas, Color, draw, icons, text};
use kern_platform_traits::display::SemanticColor;

/// Display-list opcode bytes.
pub mod op {
    pub const END: u8 = 0x00;
    pub const CLEAR_CONTENT: u8 = 0x01;
    pub const FILL_RECT: u8 = 0x02;
    pub const DRAW_RECT: u8 = 0x03;
    pub const HLINE: u8 = 0x04;
    pub const VLINE: u8 = 0x05;
    pub const PIXEL: u8 = 0x06;
    pub const TEXT: u8 = 0x07;
    pub const ICON8: u8 = 0x08;
}

#[inline(always)]
const fn decode_color(raw: u8) -> Color {
    let sem = match raw {
        0 => SemanticColor::Bg,
        1 => SemanticColor::Fg,
        2 => SemanticColor::Invert,
        3 => SemanticColor::Muted,
        4 => SemanticColor::Accent,
        5 => SemanticColor::Warn,
        _ => SemanticColor::Danger,
    };
    Canvas::color_from_semantic(sem)
}

/// Zero-allocation display-list writer over a caller-provided byte slice.
pub struct DisplayListWriter<'a> {
    buf: &'a mut [u8],
    pos: usize,
}

impl<'a> DisplayListWriter<'a> {
    pub fn new(buf: &'a mut [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    #[inline(always)]
    pub const fn len(&self) -> usize {
        self.pos
    }

    #[inline(always)]
    pub const fn is_empty(&self) -> bool {
        self.pos == 0
    }

    #[inline(always)]
    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.pos]
    }

    fn push_bytes(&mut self, data: &[u8]) -> bool {
        if self.pos + data.len() > self.buf.len() {
            return false;
        }
        self.buf[self.pos..self.pos + data.len()].copy_from_slice(data);
        self.pos += data.len();
        true
    }

    pub fn clear_content(&mut self) -> bool {
        self.push_bytes(&[op::CLEAR_CONTENT])
    }

    pub fn fill_rect(&mut self, x: u8, y: u8, w: u8, h: u8, color: SemanticColor) -> bool {
        self.push_bytes(&[op::FILL_RECT, x, y, w, h, color as u8])
    }

    pub fn draw_rect(&mut self, x: u8, y: u8, w: u8, h: u8, color: SemanticColor) -> bool {
        self.push_bytes(&[op::DRAW_RECT, x, y, w, h, color as u8])
    }

    pub fn hline(&mut self, x: u8, y: u8, len: u8, color: SemanticColor) -> bool {
        self.push_bytes(&[op::HLINE, x, y, len, color as u8])
    }

    pub fn vline(&mut self, x: u8, y: u8, len: u8, color: SemanticColor) -> bool {
        self.push_bytes(&[op::VLINE, x, y, len, color as u8])
    }

    pub fn pixel(&mut self, x: u8, y: u8, color: SemanticColor) -> bool {
        self.push_bytes(&[op::PIXEL, x, y, color as u8])
    }

    /// Encode a text draw command (`font_id`: `0` = TomThumb 4×6, `1` = MuMatrix 6×8).
    pub fn text(&mut self, x: u8, y: u8, font_id: u8, color: SemanticColor, s: &str) -> bool {
        let bytes = s.as_bytes();
        let n = bytes.len().min(63);
        if self.pos + 6 + n > self.buf.len() {
            return false;
        }
        self.push_bytes(&[op::TEXT, x, y, font_id, color as u8, n as u8]);
        self.push_bytes(&bytes[..n])
    }

    pub fn icon8(&mut self, x: u8, y: u8, icon_id: u8, color: SemanticColor) -> bool {
        self.push_bytes(&[op::ICON8, x, y, icon_id, color as u8])
    }
}

/// Execute a compact display list onto `canvas`, returning the number of commands executed.
///
/// Malformed or truncated trailing commands stop cleanly without panicking.
pub fn execute_display_list(canvas: &mut Canvas, cmds: &[u8]) -> usize {
    let mut i = 0usize;
    let mut count = 0usize;
    while i < cmds.len() {
        let opcode = cmds[i];
        i += 1;
        match opcode {
            op::END => break,
            op::CLEAR_CONTENT => {
                canvas.clear_content();
                count += 1;
            }
            op::FILL_RECT => {
                if i + 5 > cmds.len() {
                    break;
                }
                canvas.fill_rect(
                    cmds[i],
                    cmds[i + 1],
                    cmds[i + 2],
                    cmds[i + 3],
                    decode_color(cmds[i + 4]),
                );
                i += 5;
                count += 1;
            }
            op::DRAW_RECT => {
                if i + 5 > cmds.len() {
                    break;
                }
                canvas.draw_rect(
                    cmds[i],
                    cmds[i + 1],
                    cmds[i + 2],
                    cmds[i + 3],
                    decode_color(cmds[i + 4]),
                );
                i += 5;
                count += 1;
            }
            op::HLINE => {
                if i + 4 > cmds.len() {
                    break;
                }
                canvas.draw_horizontal_line(
                    cmds[i],
                    cmds[i + 1],
                    cmds[i + 2],
                    decode_color(cmds[i + 3]),
                );
                i += 4;
                count += 1;
            }
            op::VLINE => {
                if i + 4 > cmds.len() {
                    break;
                }
                canvas.draw_vertical_line(
                    cmds[i],
                    cmds[i + 1],
                    cmds[i + 2],
                    decode_color(cmds[i + 3]),
                );
                i += 4;
                count += 1;
            }
            op::PIXEL => {
                if i + 3 > cmds.len() {
                    break;
                }
                canvas.draw_pixel(cmds[i], cmds[i + 1], decode_color(cmds[i + 2]));
                i += 3;
                count += 1;
            }
            op::TEXT => {
                if i + 5 > cmds.len() {
                    break;
                }
                let x = cmds[i] as i16;
                let y = cmds[i + 1] as i16;
                let font = if cmds[i + 2] == 0 {
                    &TOMTHUMB
                } else {
                    &MUMATRIX
                };
                let color = decode_color(cmds[i + 3]);
                let slen = cmds[i + 4] as usize;
                i += 5;
                if i + slen > cmds.len() {
                    break;
                }
                if let Ok(s) = core::str::from_utf8(&cmds[i..i + slen]) {
                    text::draw_str(canvas, x, y, s, font, color);
                }
                i += slen;
                count += 1;
            }
            op::ICON8 => {
                if i + 4 > cmds.len() {
                    break;
                }
                let mut ext = [0u8; 8];
                if let Some(bits) = icons::resolve_icon_8(cmds[i + 2], &mut ext) {
                    draw::draw_bitmap(
                        canvas,
                        cmds[i] as i16,
                        cmds[i + 1] as i16,
                        8,
                        8,
                        bits,
                        decode_color(cmds[i + 3]),
                    );
                }
                i += 4;
                count += 1;
            }
            _ => break,
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use kern_platform_traits::display::PagedFramebuffer;

    #[test]
    fn display_list_executes_batch_and_tracks_dirty_tiles() {
        let mut canvas = Canvas::new();
        canvas.clear_dirty();
        assert_eq!(canvas.dirty_tiles(), 0);

        let mut buf = [0u8; 128];
        let mut w = DisplayListWriter::new(&mut buf);
        assert!(w.fill_rect(4, 16, 20, 8, SemanticColor::Fg));
        assert!(w.hline(64, 24, 30, SemanticColor::Fg));
        assert!(w.text(8, 40, 0, SemanticColor::Fg, "KERN"));
        assert!(w.pixel(127, 63, SemanticColor::Fg));

        let n = execute_display_list(&mut canvas, w.as_bytes());
        assert_eq!(n, 4);

        let tiles = canvas.dirty_tiles();
        // Page 2 (y=16..23), tile 0 (x=0..31) -> bit 8
        assert_ne!(tiles & (1u32 << 8), 0);
        // Page 3 (y=24..31), tile 2 (x=64..95) -> bit 14
        assert_ne!(tiles & (1u32 << 14), 0);
        // Page 7 (y=56..63), tile 3 (x=96..127) -> bit 31
        assert_ne!(tiles & (1u32 << 31), 0);
        // Page 0 (status bar) untouched!
        assert_eq!(tiles & 0x0F, 0);
    }

    #[test]
    fn clear_content_preserves_status_bar_page() {
        let mut canvas = Canvas::new();
        canvas.fill_rect(0, 0, 128, 8, Color::Fill);
        canvas.clear_dirty();
        canvas.clear_content();
        assert_eq!(canvas.dirty_mask(), 0xFE);
        assert_eq!(canvas.dirty_tiles(), 0xFFFF_FFF0);
        assert_eq!(canvas.page_bytes(0)[0], 0xFF);
    }
}
