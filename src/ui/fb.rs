//! Linux framebuffer (/dev/fbN) backend. The 320×170 logical canvas is scaled by
//! an integer factor and centred, and optionally rotated to the panel's native
//! orientation. Supports 16 bpp (RGB565) and 24/32 bpp panels.

use super::frame::{Frame, H, W};
use super::Backend;
use anyhow::{bail, Context, Result};
use embedded_graphics::pixelcolor::Rgb565;
use memmap2::{MmapMut, MmapOptions};
use std::fs::OpenOptions;
use std::os::fd::AsRawFd;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Bitfield {
    offset: u32,
    length: u32,
    msb_right: u32,
}

#[repr(C)]
#[derive(Default)]
struct VarInfo {
    xres: u32,
    yres: u32,
    xres_virtual: u32,
    yres_virtual: u32,
    xoffset: u32,
    yoffset: u32,
    bits_per_pixel: u32,
    grayscale: u32,
    red: Bitfield,
    green: Bitfield,
    blue: Bitfield,
    transp: Bitfield,
    nonstd: u32,
    activate: u32,
    height: u32,
    width: u32,
    accel_flags: u32,
    pixclock: u32,
    left_margin: u32,
    right_margin: u32,
    upper_margin: u32,
    lower_margin: u32,
    hsync_len: u32,
    vsync_len: u32,
    sync: u32,
    vmode: u32,
    rotate: u32,
    colorspace: u32,
    reserved: [u32; 4],
}

#[repr(C)]
struct FixInfo {
    id: [u8; 16],
    smem_start: libc::c_ulong,
    smem_len: u32,
    type_: u32,
    type_aux: u32,
    visual: u32,
    xpanstep: u16,
    ypanstep: u16,
    ywrapstep: u16,
    line_length: u32,
    mmio_start: libc::c_ulong,
    mmio_len: u32,
    accel: u32,
    capabilities: u16,
    reserved: [u16; 2],
}

const FBIOGET_VSCREENINFO: libc::c_ulong = 0x4600;
const FBIOGET_FSCREENINFO: libc::c_ulong = 0x4602;

pub struct Fb {
    map: MmapMut,
    /// Physical resolution.
    xres: u32,
    yres: u32,
    stride: usize,
    bpp: usize,
    base: usize,
    red: Bitfield,
    green: Bitfield,
    blue: Bitfield,
    /// Rotation of the logical canvas: 0, 90, 180, 270.
    rotate: u32,
    scale: u32,
    ox: u32,
    oy: u32,
}

/// A saved block of physical framebuffer rows.
pub struct Saved {
    rows: Vec<(usize, Vec<u8>)>,
}

impl Fb {
    pub fn open(path: &str, rotate: u32) -> Result<Self> {
        let f = OpenOptions::new().read(true).write(true).open(path).with_context(|| format!("opening {path}"))?;
        let mut var = VarInfo::default();
        let mut fix: FixInfo = unsafe { std::mem::zeroed() };
        unsafe {
            if libc::ioctl(f.as_raw_fd(), FBIOGET_VSCREENINFO as _, &mut var) < 0 {
                bail!("FBIOGET_VSCREENINFO failed on {path}");
            }
            if libc::ioctl(f.as_raw_fd(), FBIOGET_FSCREENINFO as _, &mut fix) < 0 {
                bail!("FBIOGET_FSCREENINFO failed on {path}");
            }
        }
        let bpp = var.bits_per_pixel as usize / 8;
        if !matches!(bpp, 2..=4) {
            bail!("unsupported framebuffer depth {} bpp", var.bits_per_pixel);
        }
        let stride = fix.line_length as usize;
        // A device node has no file size, so the length must be given: the
        // visible area (plus pan offset), within the driver's buffer.
        let need = (var.yoffset + var.yres) as usize * stride;
        let len = (fix.smem_len as usize).max(need);
        let map = unsafe { MmapOptions::new().len(len).map_mut(&f) }.context("mmap framebuffer")?;
        let base = var.yoffset as usize * stride + var.xoffset as usize * bpp;
        let (lw, lh) = if rotate % 180 == 90 { (H, W) } else { (W, H) };
        let scale = (var.xres / lw).min(var.yres / lh).max(1);
        let ox = var.xres.saturating_sub(lw * scale) / 2;
        let oy = var.yres.saturating_sub(lh * scale) / 2;
        tracing::info!(
            "framebuffer {path}: {}x{} {}bpp stride {stride}, rotate {rotate}, scale {scale}",
            var.xres,
            var.yres,
            var.bits_per_pixel
        );
        Ok(Fb {
            map,
            xres: var.xres,
            yres: var.yres,
            stride,
            bpp,
            base,
            red: var.red,
            green: var.green,
            blue: var.blue,
            rotate,
            scale,
            ox,
            oy,
        })
    }

    fn encode(&self, c: Rgb565) -> u32 {
        // Expand to 8 bits per channel, then cut down to the framebuffer's channel width.
        let rgb = super::frame::to_rgb888(c);
        let chan = |v8: u32, f: &Bitfield| -> u32 {
            let len = f.length.min(8);
            ((v8 & 0xff) >> (8 - len)) << f.offset
        };
        chan(rgb >> 16, &self.red) | chan(rgb >> 8, &self.green) | chan(rgb, &self.blue)
    }

    fn put(&mut self, x: u32, y: u32, v: u32) {
        if x >= self.xres || y >= self.yres {
            return;
        }
        let i = self.base + y as usize * self.stride + x as usize * self.bpp;
        if i + self.bpp <= self.map.len() {
            self.map[i..i + self.bpp].copy_from_slice(&v.to_le_bytes()[..self.bpp]);
        }
    }

    /// Logical (x, y) to the physical top-left of its scaled block.
    fn phys(&self, x: u32, y: u32) -> (u32, u32) {
        let (x, y) = match self.rotate {
            90 => (H - 1 - y, x),
            180 => (W - 1 - x, H - 1 - y),
            270 => (y, W - 1 - x),
            _ => (x, y),
        };
        (self.ox + x * self.scale, self.oy + y * self.scale)
    }

    /// Physical row span covering a logical rect.
    fn phys_rect(&self, x: u32, y: u32, w: u32, h: u32) -> (u32, u32, u32, u32) {
        let (ax, ay) = self.phys(x, y);
        let (bx, by) = self.phys(x + w - 1, y + h - 1);
        let (x0, x1) = (ax.min(bx), ax.max(bx) + self.scale);
        let (y0, y1) = (ay.min(by), ay.max(by) + self.scale);
        (x0, y0, x1.min(self.xres), y1.min(self.yres))
    }
}

impl Backend for Fb {
    fn blit(&mut self, f: &Frame, x: u32, y: u32) {
        for row in 0..f.h {
            for col in 0..f.w {
                let (lx, ly) = (x + col, y + row);
                if lx >= W || ly >= H {
                    continue;
                }
                let v = self.encode(f.px[(row * f.w + col) as usize]);
                let (px, py) = self.phys(lx, ly);
                for dy in 0..self.scale {
                    for dx in 0..self.scale {
                        self.put(px + dx, py + dy, v);
                    }
                }
            }
        }
    }

    fn save(&mut self, x: u32, y: u32, w: u32, h: u32) -> Box<dyn std::any::Any> {
        let (x0, y0, x1, y1) = self.phys_rect(x, y, w, h);
        let rows = (y0..y1)
            .filter_map(|py| {
                let i = self.base + py as usize * self.stride + x0 as usize * self.bpp;
                let j = i + (x1 - x0) as usize * self.bpp;
                (j <= self.map.len()).then(|| (i, self.map[i..j].to_vec()))
            })
            .collect();
        Box::new(Saved { rows })
    }

    fn restore(&mut self, saved: Box<dyn std::any::Any>) {
        if let Ok(s) = saved.downcast::<Saved>() {
            for (i, data) in s.rows {
                self.map[i..i + data.len()].copy_from_slice(&data);
            }
        }
    }
}
