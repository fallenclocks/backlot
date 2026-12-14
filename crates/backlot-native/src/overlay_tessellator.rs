//! 100% safe CPU 2D quad/line/text tessellator and embedded 8x8 ASCII bitmap font atlas for the
//! live DX12 overlay renderer and software test rasterizer.

use crate::dx12_overlay::{OverlayColor, OverlayCommand, OverlayDrawList};

pub const MAX_OVERLAY_VERTICES: usize = 32_768;
pub const MAX_OVERLAY_INDICES: usize = 65_536;
pub const FONT_ATLAS_COLS: u32 = 16;
pub const FONT_ATLAS_ROWS: u32 = 8;
pub const GLYPH_W: u32 = 8;
pub const GLYPH_H: u32 = 8;
pub const FONT_ATLAS_W: u32 = FONT_ATLAS_COLS * GLYPH_W; // 128
pub const FONT_ATLAS_H: u32 = FONT_ATLAS_ROWS * GLYPH_H; // 64

/// Standard 8x8 monochrome bitmap glyphs for printable ASCII `0x20..=0x7F` (bit 0 = leftmost pixel).
#[rustfmt::skip]
const FONT_8X8_GLYPHS: [[u8; 8]; 96] = [
    [0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00], // 0x20 ' '
    [0x18,0x3C,0x3C,0x18,0x18,0x00,0x18,0x00], // 0x21 '!'
    [0x36,0x36,0x24,0x00,0x00,0x00,0x00,0x00], // 0x22 '"'
    [0x36,0x36,0x7F,0x36,0x7F,0x36,0x36,0x00], // 0x23 '#'
    [0x0C,0x3E,0x03,0x1E,0x30,0x1F,0x0C,0x00], // 0x24 '$'
    [0x00,0x63,0x33,0x18,0x0C,0x66,0x63,0x00], // 0x25 '%'
    [0x1C,0x36,0x1C,0x6E,0x3B,0x33,0x6E,0x00], // 0x26 '&'
    [0x06,0x06,0x03,0x00,0x00,0x00,0x00,0x00], // 0x27 '\''
    [0x18,0x0C,0x06,0x06,0x06,0x0C,0x18,0x00], // 0x28 '('
    [0x06,0x0C,0x18,0x18,0x18,0x0C,0x06,0x00], // 0x29 ')'
    [0x00,0x66,0x3C,0xFF,0x3C,0x66,0x00,0x00], // 0x2A '*'
    [0x00,0x0C,0x0C,0x3F,0x0C,0x0C,0x00,0x00], // 0x2B '+'
    [0x00,0x00,0x00,0x00,0x00,0x0C,0x0C,0x06], // 0x2C ','
    [0x00,0x00,0x00,0x3F,0x00,0x00,0x00,0x00], // 0x2D '-'
    [0x00,0x00,0x00,0x00,0x00,0x0C,0x0C,0x00], // 0x2E '.'
    [0x60,0x30,0x18,0x0C,0x06,0x03,0x01,0x00], // 0x2F '/'
    [0x3E,0x63,0x73,0x7B,0x6F,0x67,0x3E,0x00], // 0x30 '0'
    [0x0C,0x0E,0x0C,0x0C,0x0C,0x0C,0x3F,0x00], // 0x31 '1'
    [0x1E,0x33,0x30,0x1C,0x06,0x33,0x3F,0x00], // 0x32 '2'
    [0x1E,0x33,0x30,0x1C,0x30,0x33,0x1E,0x00], // 0x33 '3'
    [0x38,0x3C,0x36,0x33,0x7F,0x30,0x78,0x00], // 0x34 '4'
    [0x3F,0x03,0x1F,0x30,0x30,0x33,0x1E,0x00], // 0x35 '5'
    [0x1C,0x06,0x03,0x1F,0x33,0x33,0x1E,0x00], // 0x36 '6'
    [0x3F,0x33,0x30,0x18,0x0C,0x0C,0x0C,0x00], // 0x37 '7'
    [0x1E,0x33,0x33,0x1E,0x33,0x33,0x1E,0x00], // 0x38 '8'
    [0x1E,0x33,0x33,0x3E,0x30,0x18,0x0E,0x00], // 0x39 '9'
    [0x00,0x0C,0x0C,0x00,0x00,0x0C,0x0C,0x00], // 0x3A ':'
    [0x00,0x0C,0x0C,0x00,0x00,0x0C,0x0C,0x06], // 0x3B ';'
    [0x18,0x0C,0x06,0x03,0x06,0x0C,0x18,0x00], // 0x3C '<'
    [0x00,0x00,0x3F,0x00,0x00,0x3F,0x00,0x00], // 0x3D '='
    [0x06,0x0C,0x18,0x30,0x18,0x0C,0x06,0x00], // 0x3E '>'
    [0x1E,0x33,0x30,0x18,0x0C,0x00,0x0C,0x00], // 0x3F '?'
    [0x3E,0x63,0x7B,0x7B,0x7B,0x03,0x1E,0x00], // 0x40 '@'
    [0x0C,0x1E,0x33,0x33,0x3F,0x33,0x33,0x00], // 0x41 'A'
    [0x3F,0x66,0x66,0x3E,0x66,0x66,0x3F,0x00], // 0x42 'B'
    [0x3C,0x66,0x03,0x03,0x03,0x66,0x3C,0x00], // 0x43 'C'
    [0x1F,0x36,0x66,0x66,0x66,0x36,0x1F,0x00], // 0x44 'D'
    [0x7F,0x46,0x16,0x1E,0x16,0x46,0x7F,0x00], // 0x45 'E'
    [0x7F,0x46,0x16,0x1E,0x16,0x06,0x0F,0x00], // 0x46 'F'
    [0x3C,0x66,0x03,0x03,0x73,0x66,0x7C,0x00], // 0x47 'G'
    [0x33,0x33,0x33,0x3F,0x33,0x33,0x33,0x00], // 0x48 'H'
    [0x1E,0x0C,0x0C,0x0C,0x0C,0x0C,0x1E,0x00], // 0x49 'I'
    [0x78,0x30,0x30,0x30,0x33,0x33,0x1E,0x00], // 0x4A 'J'
    [0x67,0x66,0x36,0x1E,0x36,0x66,0x67,0x00], // 0x4B 'K'
    [0x0F,0x06,0x06,0x06,0x46,0x66,0x7F,0x00], // 0x4C 'L'
    [0x63,0x77,0x7F,0x7F,0x6B,0x63,0x63,0x00], // 0x4D 'M'
    [0x63,0x67,0x6F,0x7B,0x73,0x63,0x63,0x00], // 0x4E 'N'
    [0x1C,0x36,0x63,0x63,0x63,0x36,0x1C,0x00], // 0x4F 'O'
    [0x3F,0x66,0x66,0x3E,0x06,0x06,0x0F,0x00], // 0x50 'P'
    [0x1E,0x33,0x33,0x33,0x3B,0x1E,0x38,0x00], // 0x51 'Q'
    [0x3F,0x66,0x66,0x3E,0x36,0x66,0x67,0x00], // 0x52 'R'
    [0x1E,0x33,0x07,0x0E,0x38,0x33,0x1E,0x00], // 0x53 'S'
    [0x3F,0x2D,0x0C,0x0C,0x0C,0x0C,0x1E,0x00], // 0x54 'T'
    [0x33,0x33,0x33,0x33,0x33,0x33,0x3F,0x00], // 0x55 'U'
    [0x33,0x33,0x33,0x33,0x33,0x1E,0x0C,0x00], // 0x56 'V'
    [0x63,0x63,0x63,0x6B,0x7F,0x77,0x63,0x00], // 0x57 'W'
    [0x63,0x63,0x36,0x1C,0x1C,0x36,0x63,0x00], // 0x58 'X'
    [0x33,0x33,0x33,0x1E,0x0C,0x0C,0x1E,0x00], // 0x59 'Y'
    [0x7F,0x63,0x31,0x18,0x4C,0x66,0x7F,0x00], // 0x5A 'Z'
    [0x1E,0x06,0x06,0x06,0x06,0x06,0x1E,0x00], // 0x5B '['
    [0x03,0x06,0x0C,0x18,0x30,0x60,0x40,0x00], // 0x5C '\'
    [0x1E,0x18,0x18,0x18,0x18,0x18,0x1E,0x00], // 0x5D ']'
    [0x08,0x1C,0x36,0x63,0x00,0x00,0x00,0x00], // 0x5E '^'
    [0x00,0x00,0x00,0x00,0x00,0x00,0x00,0xFF], // 0x5F '_'
    [0x0C,0x0C,0x18,0x00,0x00,0x00,0x00,0x00], // 0x60 '`'
    [0x00,0x00,0x1E,0x30,0x3E,0x33,0x6E,0x00], // 0x61 'a'
    [0x07,0x06,0x06,0x3E,0x66,0x66,0x3B,0x00], // 0x62 'b'
    [0x00,0x00,0x1E,0x33,0x03,0x33,0x1E,0x00], // 0x63 'c'
    [0x38,0x30,0x30,0x3E,0x33,0x33,0x6E,0x00], // 0x64 'd'
    [0x00,0x00,0x1E,0x33,0x3F,0x03,0x1E,0x00], // 0x65 'e'
    [0x1C,0x36,0x06,0x0F,0x06,0x06,0x0F,0x00], // 0x66 'f'
    [0x00,0x00,0x6E,0x33,0x33,0x3E,0x30,0x1F], // 0x67 'g'
    [0x07,0x06,0x36,0x6E,0x66,0x66,0x67,0x00], // 0x68 'h'
    [0x0C,0x00,0x0E,0x0C,0x0C,0x0C,0x1E,0x00], // 0x69 'i'
    [0x30,0x00,0x30,0x30,0x30,0x33,0x33,0x1E], // 0x6A 'j'
    [0x07,0x06,0x66,0x36,0x1E,0x36,0x67,0x00], // 0x6B 'k'
    [0x0E,0x0C,0x0C,0x0C,0x0C,0x0C,0x1E,0x00], // 0x6C 'l'
    [0x00,0x00,0x33,0x7F,0x7F,0x6B,0x63,0x00], // 0x6D 'm'
    [0x00,0x00,0x1F,0x33,0x33,0x33,0x33,0x00], // 0x6E 'n'
    [0x00,0x00,0x1E,0x33,0x33,0x33,0x1E,0x00], // 0x6F 'o'
    [0x00,0x00,0x3B,0x66,0x66,0x3E,0x06,0x0F], // 0x70 'p'
    [0x00,0x00,0x6E,0x33,0x33,0x3E,0x30,0x78], // 0x71 'q'
    [0x00,0x00,0x3B,0x6E,0x66,0x06,0x0F,0x00], // 0x72 'r'
    [0x00,0x00,0x3E,0x03,0x1E,0x30,0x1F,0x00], // 0x73 's'
    [0x08,0x0C,0x3E,0x0C,0x0C,0x2C,0x18,0x00], // 0x74 't'
    [0x00,0x00,0x33,0x33,0x33,0x33,0x6E,0x00], // 0x75 'u'
    [0x00,0x00,0x33,0x33,0x33,0x1E,0x0C,0x00], // 0x76 'v'
    [0x00,0x00,0x63,0x6B,0x7F,0x7F,0x36,0x00], // 0x77 'w'
    [0x00,0x00,0x63,0x36,0x1C,0x36,0x63,0x00], // 0x78 'x'
    [0x00,0x00,0x33,0x33,0x33,0x3E,0x30,0x1F], // 0x79 'y'
    [0x00,0x00,0x3F,0x19,0x0C,0x26,0x3F,0x00], // 0x7A 'z'
    [0x38,0x0C,0x0C,0x07,0x0C,0x0C,0x38,0x00], // 0x7B '{'
    [0x18,0x18,0x18,0x00,0x18,0x18,0x18,0x00], // 0x7C '|'
    [0x07,0x0C,0x0C,0x38,0x0C,0x0C,0x07,0x00], // 0x7D '}'
    [0x6E,0x3B,0x00,0x00,0x00,0x00,0x00,0x00], // 0x7E '~'
    [0xFF,0x81,0x81,0x81,0x81,0x81,0x81,0xFF], // 0x7F DEL / fallback box
];

/// Return the 8x8 bitmap rows for `ch` (bit 0 = leftmost pixel).
pub fn glyph_bitmap_8x8(ch: char) -> [u8; 8] {
    let code = ch as u32;
    if (0x20..=0x7F).contains(&code) {
        FONT_8X8_GLYPHS[(code - 0x20) as usize]
    } else {
        FONT_8X8_GLYPHS[0x7F - 0x20]
    }
}

/// Build the 128x64 RGBA8 bitmap font atlas containing ASCII `0x20..=0x7F` (16x6 tiles of 8x8),
/// plus a 2x2 opaque white texel block at `(0..2, 0..2)` for solid color primitive shading.
pub fn build_font_atlas_rgba8() -> (u32, u32, Vec<u8>) {
    let w = FONT_ATLAS_W as usize;
    let h = FONT_ATLAS_H as usize;
    let mut rgba = vec![255u8; w * h * 4];
    for px in rgba.as_chunks_mut::<4>().0 {
        px[3] = 0;
    }

    for idx in 0..96u32 {
        let cell_col = idx % FONT_ATLAS_COLS;
        let cell_row = idx / FONT_ATLAS_COLS;
        let glyph = FONT_8X8_GLYPHS[idx as usize];
        for (ry, &row_bits) in glyph.iter().enumerate() {
            let py = (cell_row * GLYPH_H + ry as u32) as usize;
            for rx in 0..GLYPH_W {
                let on = ((row_bits >> rx) & 1) != 0;
                if on {
                    let px = (cell_col * GLYPH_W + rx) as usize;
                    let off = (py * w + px) * 4;
                    rgba[off] = 255;
                    rgba[off + 1] = 255;
                    rgba[off + 2] = 255;
                    rgba[off + 3] = 255;
                }
            }
        }
    }

    // Reserve a solid white 2x2 texel block inside space cell (0, 0) for solid quads/lines.
    for py in 0..2usize {
        for px in 0..2usize {
            let off = (py * w + px) * 4;
            rgba[off] = 255;
            rgba[off + 1] = 255;
            rgba[off + 2] = 255;
            rgba[off + 3] = 255;
        }
    }

    (FONT_ATLAS_W, FONT_ATLAS_H, rgba)
}

/// High-DPI TrueType font atlas dimensions on Windows (`16x8` grid of `16x32` Consolas cells).
pub const HD_FONT_ATLAS_W: u32 = 256;
pub const HD_FONT_ATLAS_H: u32 = 256;

/// Build a crisp supersampled `256x256` RGBA8 TrueType font atlas (`Consolas`, `16x8` tiles of
/// `16x32` px) on Windows via GDI for razor-sharp DX12 overlay typography, falling back to the
/// embedded 8x8 bitmap atlas on non-Windows hosts or if GDI is unavailable.
pub fn build_hd_font_atlas_rgba8() -> (u32, u32, Vec<u8>) {
    #[cfg(target_os = "windows")]
    {
        if let Some(atlas) = win32_gdi_font::build_consolas_atlas_rgba8() {
            return atlas;
        }
    }
    build_font_atlas_rgba8()
}

#[cfg(target_os = "windows")]
mod win32_gdi_font {
    #![allow(unsafe_code)]

    use core::ffi::c_void;

    use super::{FONT_ATLAS_COLS, HD_FONT_ATLAS_H, HD_FONT_ATLAS_W};

    type Hdc = *mut c_void;
    type Hbitmap = *mut c_void;
    type Hfont = *mut c_void;
    type Hgdiobj = *mut c_void;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct BitmapInfoHeader {
        bi_size: u32,
        bi_width: i32,
        bi_height: i32,
        bi_planes: u16,
        bi_bit_count: u16,
        bi_compression: u32,
        bi_size_image: u32,
        bi_x_pels_per_meter: i32,
        bi_y_pels_per_meter: i32,
        bi_clr_used: u32,
        bi_clr_important: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct BitmapInfo {
        bmi_header: BitmapInfoHeader,
        bmi_colors: [u32; 1],
    }

    #[link(name = "user32")]
    extern "system" {
        fn DrawTextW(
            hdc: Hdc,
            lpch_text: *const u16,
            cch_text: i32,
            lprc: *mut Rect,
            format: u32,
        ) -> i32;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn CreateCompatibleDC(hdc: Hdc) -> Hdc;
        fn DeleteDC(hdc: Hdc) -> i32;
        fn CreateDIBSection(
            hdc: Hdc,
            pbmi: *const BitmapInfo,
            usage: u32,
            ppv_bits: *mut *mut c_void,
            h_section: *mut c_void,
            offset: u32,
        ) -> Hbitmap;
        fn SelectObject(hdc: Hdc, h: Hgdiobj) -> Hgdiobj;
        fn DeleteObject(ho: Hgdiobj) -> i32;
        fn CreateFontW(
            c_height: i32,
            c_width: i32,
            c_escapement: i32,
            c_orientation: i32,
            c_weight: i32,
            b_italic: u32,
            b_underline: u32,
            b_strike_out: u32,
            i_char_set: u32,
            i_out_precision: u32,
            i_clip_precision: u32,
            i_quality: u32,
            i_pitch_and_family: u32,
            psz_face_name: *const u16,
        ) -> Hfont;
        fn SetTextColor(hdc: Hdc, color: u32) -> u32;
        fn SetBkMode(hdc: Hdc, mode: i32) -> i32;
    }

    const BI_RGB: u32 = 0;
    const DIB_RGB_COLORS: u32 = 0;
    const TRANSPARENT_BK: i32 = 1;
    const ANTIALIASED_QUALITY: u32 = 4;
    const DT_CENTER: u32 = 0x0001;
    const DT_VCENTER: u32 = 0x0004;
    const DT_SINGLELINE: u32 = 0x0020;
    const DT_NOPREFIX: u32 = 0x0800;

    pub fn build_consolas_atlas_rgba8() -> Option<(u32, u32, Vec<u8>)> {
        let w = HD_FONT_ATLAS_W as usize;
        let h = HD_FONT_ATLAS_H as usize;
        let cell_w = (HD_FONT_ATLAS_W / FONT_ATLAS_COLS) as i32; // 16
        let cell_h = 32i32;

        unsafe {
            let dc = CreateCompatibleDC(core::ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            let bmi = BitmapInfo {
                bmi_header: BitmapInfoHeader {
                    bi_size: core::mem::size_of::<BitmapInfoHeader>() as u32,
                    bi_width: w as i32,
                    bi_height: -(h as i32),
                    bi_planes: 1,
                    bi_bit_count: 32,
                    bi_compression: BI_RGB,
                    ..BitmapInfoHeader::default()
                },
                bmi_colors: [0],
            };
            let mut bits: *mut c_void = core::ptr::null_mut();
            let bmp = CreateDIBSection(
                dc,
                &bmi,
                DIB_RGB_COLORS,
                &mut bits,
                core::ptr::null_mut(),
                0,
            );
            if bmp.is_null() || bits.is_null() {
                let _ = DeleteDC(dc);
                return None;
            }
            let old_bmp = SelectObject(dc, bmp);
            let px_slice = core::slice::from_raw_parts_mut(bits.cast::<u32>(), w * h);
            px_slice.fill(0);

            let face: Vec<u16> = "Consolas\0".encode_utf16().collect();
            let font = CreateFontW(
                -26,
                0,
                0,
                0,
                600,
                0,
                0,
                0,
                0,
                0,
                0,
                ANTIALIASED_QUALITY,
                0,
                face.as_ptr(),
            );
            if font.is_null() {
                let _ = SelectObject(dc, old_bmp);
                let _ = DeleteObject(bmp);
                let _ = DeleteDC(dc);
                return None;
            }
            let old_font = SelectObject(dc, font);
            let _ = SetBkMode(dc, TRANSPARENT_BK);
            let _ = SetTextColor(dc, 0x00FF_FFFF);

            for idx in 1..96u32 {
                let ch = (0x20 + idx) as u16;
                let glyph_buf = [ch, 0u16];
                let col = (idx % FONT_ATLAS_COLS) as i32;
                let row = (idx / FONT_ATLAS_COLS) as i32;
                let mut rc = Rect {
                    left: col * cell_w,
                    top: row * cell_h,
                    right: (col + 1) * cell_w,
                    bottom: (row + 1) * cell_h,
                };
                let _ = DrawTextW(
                    dc,
                    glyph_buf.as_ptr(),
                    1,
                    &mut rc,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
            }

            let mut rgba = vec![0u8; w * h * 4];
            for (i, &pixel) in px_slice.iter().enumerate() {
                let r = ((pixel >> 16) & 0xFF) as u8;
                let g = ((pixel >> 8) & 0xFF) as u8;
                let b = (pixel & 0xFF) as u8;
                let cov = r.max(g).max(b);
                let off = i * 4;
                rgba[off] = 255;
                rgba[off + 1] = 255;
                rgba[off + 2] = 255;
                rgba[off + 3] = cov;
            }

            // Solid 6x6 opaque white block at top-left of space cell (0,0) for solid quads/lines.
            for py in 0..6usize {
                for px in 0..6usize {
                    let off = (py * w + px) * 4;
                    rgba[off] = 255;
                    rgba[off + 1] = 255;
                    rgba[off + 2] = 255;
                    rgba[off + 3] = 255;
                }
            }

            let _ = SelectObject(dc, old_font);
            let _ = DeleteObject(font);
            let _ = SelectObject(dc, old_bmp);
            let _ = DeleteObject(bmp);
            let _ = DeleteDC(dc);

            Some((HD_FONT_ATLAS_W, HD_FONT_ATLAS_H, rgba))
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayVertex {
    pub pos_ndc: [f32; 2],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

#[derive(Debug, Clone, Default)]
pub struct TessellatedOverlay {
    pub vertices: Vec<OverlayVertex>,
    pub indices: Vec<u32>,
    pub viewport_w: u32,
    pub viewport_h: u32,
}

#[inline]
fn color_norm(c: OverlayColor) -> [f32; 4] {
    [
        c.r as f32 / 255.0,
        c.g as f32 / 255.0,
        c.b as f32 / 255.0,
        c.a as f32 / 255.0,
    ]
}

#[inline]
fn to_ndc(px: f32, py: f32, vw: f32, vh: f32) -> [f32; 2] {
    let x = if px.is_finite() { px } else { 0.0 };
    let y = if py.is_finite() { py } else { 0.0 };
    [(x / vw) * 2.0 - 1.0, 1.0 - (y / vh) * 2.0]
}

fn push_quad(
    out: &mut TessellatedOverlay,
    p: [[f32; 2]; 4],
    uv: [[f32; 2]; 4],
    color: [f32; 4],
) -> bool {
    if out.vertices.len() + 4 > MAX_OVERLAY_VERTICES || out.indices.len() + 6 > MAX_OVERLAY_INDICES
    {
        return false;
    }
    let base = out.vertices.len() as u32;
    for i in 0..4 {
        out.vertices.push(OverlayVertex {
            pos_ndc: p[i],
            uv: uv[i],
            color,
        });
    }
    out.indices
        .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    true
}

fn push_solid_rect(
    out: &mut TessellatedOverlay,
    rect: [f32; 4],
    color: [f32; 4],
    viewport: [f32; 2],
) -> bool {
    let [x, y, rw, rh] = rect;
    let [vw, vh] = viewport;
    if !x.is_finite() || !y.is_finite() || !rw.is_finite() || !rh.is_finite() || rw <= 0.0 || rh <= 0.0 {
        return true;
    }
    let solid_uv = [0.5 / FONT_ATLAS_W as f32, 0.5 / FONT_ATLAS_H as f32];
    push_quad(
        out,
        [
            to_ndc(x, y, vw, vh),
            to_ndc(x + rw, y, vw, vh),
            to_ndc(x + rw, y + rh, vw, vh),
            to_ndc(x, y + rh, vw, vh),
        ],
        [solid_uv; 4],
        color,
    )
}

/// Convert an [`OverlayDrawList`] into indexed 2D NDC triangles sampling the embedded font atlas.
pub fn tessellate_draw_list(dl: &OverlayDrawList) -> TessellatedOverlay {
    let vp_w = dl.viewport_w.max(1);
    let vp_h = dl.viewport_h.max(1);
    let vw = vp_w as f32;
    let vh = vp_h as f32;

    let mut out = TessellatedOverlay {
        vertices: Vec::with_capacity(dl.commands.len().saturating_mul(4).min(MAX_OVERLAY_VERTICES)),
        indices: Vec::with_capacity(dl.commands.len().saturating_mul(6).min(MAX_OVERLAY_INDICES)),
        viewport_w: vp_w,
        viewport_h: vp_h,
    };
    let solid_uv = [0.5 / FONT_ATLAS_W as f32, 0.5 / FONT_ATLAS_H as f32];

    for cmd in &dl.commands {
        match cmd {
            OverlayCommand::Inspect { .. } => {}
            OverlayCommand::FilledRect {
                x,
                y,
                w,
                h,
                color,
            } => {
                if !push_solid_rect(&mut out, [*x, *y, *w, *h], color_norm(*color), [vw, vh]) {
                    break;
                }
            }
            OverlayCommand::RectOutline {
                x,
                y,
                w,
                h,
                thickness,
                color,
            } => {
                let c = color_norm(*color);
                let t = thickness.max(1.0).min(*w * 0.5).min(*h * 0.5);
                let vp = [vw, vh];
                if !push_solid_rect(&mut out, [*x, *y, *w, t], c, vp)
                    || !push_solid_rect(&mut out, [*x, *y + *h - t, *w, t], c, vp)
                    || !push_solid_rect(&mut out, [*x, *y + t, t, (*h - 2.0 * t).max(0.0)], c, vp)
                    || !push_solid_rect(
                        &mut out,
                        [*x + *w - t, *y + t, t, (*h - 2.0 * t).max(0.0)],
                        c,
                        vp,
                    )
                {
                    break;
                }
            }
            OverlayCommand::Line2D {
                x0,
                y0,
                x1,
                y1,
                thickness,
                color,
            } => {
                let dx = x1 - x0;
                let dy = y1 - y0;
                let len = (dx * dx + dy * dy).sqrt();
                if !len.is_finite() || len < 1e-4 {
                    continue;
                }
                let half_t = thickness.max(1.0) * 0.5;
                let nx = (-dy / len) * half_t;
                let ny = (dx / len) * half_t;
                if !push_quad(
                    &mut out,
                    [
                        to_ndc(x0 + nx, y0 + ny, vw, vh),
                        to_ndc(x1 + nx, y1 + ny, vw, vh),
                        to_ndc(x1 - nx, y1 - ny, vw, vh),
                        to_ndc(x0 - nx, y0 - ny, vw, vh),
                    ],
                    [solid_uv; 4],
                    color_norm(*color),
                ) {
                    break;
                }
            }
            OverlayCommand::Text {
                x,
                y,
                scale,
                color,
                text,
            } => {
                let s = scale.clamp(0.5, 8.0);
                // Crisp 1:2 monospaced cell geometry matching the 16x32 HD TrueType atlas
                // (snapped to integer screen pixels so glyphs stay razor-sharp).
                let gw = (7.0 * s).round().max(4.0);
                let gh = (14.0 * s).round().max(8.0);
                let adv_x = gw;
                let mut cur_x = x.round();
                let mut cur_y = y.round();
                let c = color_norm(*color);
                let mut overflowed = false;
                let inset_u = 0.5 / HD_FONT_ATLAS_W as f32;
                let inset_v = 0.5 / HD_FONT_ATLAS_H as f32;

                for ch in text.chars() {
                    if ch == '\n' {
                        cur_x = x.round();
                        cur_y = (cur_y + gh * 1.2).round();
                        continue;
                    }
                    if ch == '\r' {
                        continue;
                    }
                    if ch == ' ' {
                        cur_x += adv_x;
                        continue;
                    }
                    let code = ch as u32;
                    let idx = if (0x20..=0x7F).contains(&code) {
                        code - 0x20
                    } else {
                        0x7F - 0x20
                    };
                    let col = idx % FONT_ATLAS_COLS;
                    let row = idx / FONT_ATLAS_COLS;
                    let u0 = (col as f32 / FONT_ATLAS_COLS as f32) + inset_u;
                    let v0 = (row as f32 / FONT_ATLAS_ROWS as f32) + inset_v;
                    let u1 = ((col + 1) as f32 / FONT_ATLAS_COLS as f32) - inset_u;
                    let v1 = ((row + 1) as f32 / FONT_ATLAS_ROWS as f32) - inset_v;
                    if !push_quad(
                        &mut out,
                        [
                            to_ndc(cur_x, cur_y, vw, vh),
                            to_ndc(cur_x + gw, cur_y, vw, vh),
                            to_ndc(cur_x + gw, cur_y + gh, vw, vh),
                            to_ndc(cur_x, cur_y + gh, vw, vh),
                        ],
                        [[u0, v0], [u1, v0], [u1, v1], [u0, v1]],
                        c,
                    ) {
                        overflowed = true;
                        break;
                    }
                    cur_x += adv_x;
                }
                if overflowed {
                    break;
                }
            }
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_atlas_has_expected_dimensions_and_solid_white_texel() {
        let (w, h, rgba) = build_font_atlas_rgba8();
        assert_eq!((w, h), (128, 64));
        assert_eq!(rgba.len(), 128 * 64 * 4);
        assert_eq!(&rgba[0..4], &[255, 255, 255, 255]);

        let (hd_w, hd_h, hd_rgba) = build_hd_font_atlas_rgba8();
        assert_eq!(hd_rgba.len(), (hd_w * hd_h * 4) as usize);
        assert_eq!(&hd_rgba[0..4], &[255, 255, 255, 255]);
    }

    #[test]
    fn tessellator_maps_ndc_corners_skips_degenerate_line_and_caps_vertices() {
        let mut dl = OverlayDrawList::default();
        dl.clear_for_tick(1, 1000, 500);
        assert!(tessellate_draw_list(&dl).vertices.is_empty());

        dl.push_filled_rect(0.0, 0.0, 1000.0, 500.0, OverlayColor::WHITE);
        let t = tessellate_draw_list(&dl);
        assert_eq!(t.vertices.len(), 4);
        assert_eq!(t.indices, vec![0, 1, 2, 0, 2, 3]);
        assert!((t.vertices[0].pos_ndc[0] + 1.0).abs() < 1e-4);
        assert!((t.vertices[0].pos_ndc[1] - 1.0).abs() < 1e-4);
        assert!((t.vertices[2].pos_ndc[0] - 1.0).abs() < 1e-4);
        assert!((t.vertices[2].pos_ndc[1] + 1.0).abs() < 1e-4);

        let mut line_dl = OverlayDrawList::default();
        line_dl.clear_for_tick(2, 800, 600);
        line_dl.push_line_2d(10.0, 10.0, 10.0, 10.0, 2.0, OverlayColor::CYAN);
        line_dl.push_text(20.0, 20.0, 1.0, OverlayColor::WHITE, "HI 1");
        let lt = tessellate_draw_list(&line_dl);
        // Zero-length line skipped; "HI 1" skips space -> 3 glyph quads (12 verts, 18 indices)
        assert_eq!(lt.vertices.len(), 12);
        assert_eq!(lt.indices.len(), 18);
        assert!(lt
            .vertices
            .iter()
            .all(|v| v.pos_ndc[0].is_finite() && v.pos_ndc[1].is_finite()));

        // Enforce vertex ceiling cleanly without panic or overflow.
        let mut big = OverlayDrawList::default();
        big.clear_for_tick(3, 1920, 1080);
        for i in 0..(MAX_OVERLAY_VERTICES / 2) {
            big.push_filled_rect((i % 100) as f32, 0.0, 4.0, 4.0, OverlayColor::CYAN);
        }
        let bt = tessellate_draw_list(&big);
        assert!(bt.vertices.len() <= MAX_OVERLAY_VERTICES);
        assert!(bt.indices.len() <= MAX_OVERLAY_INDICES);
    }
}
