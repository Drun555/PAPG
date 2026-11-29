//! Pixel renderer for PAPG watch faces. Colors are 0xRRGGBB; frames are opaque RGBA8.
mod font;
pub use font::{Font, BOLD, FIXED, SPLEEN};
#[cfg(target_arch = "wasm32")]
mod wasm;

pub const LUA_RUNTIME: &str = include_str!("runtime.lua");

pub struct Canvas {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}
impl Canvas {
    pub fn new(width: u32, height: u32) -> Self {
        let mut canvas = Self {
            width,
            height,
            pixels: vec![0; byte_len(width, height).expect("invalid canvas dimensions")],
        };
        canvas.clear(0);
        canvas
    }
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn rgba(&self) -> &[u8] {
        &self.pixels
    }
    pub fn clear(&mut self, color: u32) {
        self.pixels.as_chunks_mut::<4>().0.fill(rgba(color));
    }
    fn span(&mut self, x: i64, y: i64, width: i64, height: i64, color: u32) {
        let left = x.max(0);
        let right = x.saturating_add(width).min(i64::from(self.width));
        if left >= right {
            return;
        }
        for row in y.max(0)..y.saturating_add(height).min(i64::from(self.height)) {
            let start = (row * i64::from(self.width) + left) as usize * 4;
            let end = start + (right - left) as usize * 4;
            self.pixels[start..end]
                .as_chunks_mut::<4>()
                .0
                .fill(rgba(color));
        }
    }
    pub fn pixel(&mut self, x: i32, y: i32, color: u32) {
        self.span(x.into(), y.into(), 1, 1, color)
    }
    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: u32) {
        let (x, y, w, h) = (i64::from(x), i64::from(y), i64::from(w), i64::from(h));
        self.span(x + w.min(0), y + h.min(0), w.abs(), h.abs(), color)
    }
    pub fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: u32) {
        if w <= 0 || h <= 0 {
            return;
        }
        let (x, y, w, h) = (i64::from(x), i64::from(y), i64::from(w), i64::from(h));
        self.span(x, y, w, 1, color);
        self.span(x, y + h - 1, w, 1, color);
        self.span(x, y, 1, h, color);
        self.span(x + w - 1, y, 1, h, color);
    }
    pub fn line(&mut self, x: i32, y: i32, end_x: i32, end_y: i32, color: u32) {
        let steep = y.abs_diff(end_y) > x.abs_diff(end_x);
        let (a, b, end_a, end_b, limit) = if steep {
            (y, x, end_y, end_x, self.height)
        } else {
            (x, y, end_x, end_y, self.width)
        };
        let major = u64::from(a.abs_diff(end_a));
        if major == 0 {
            self.pixel(x, y, color);
            return;
        }
        let minor = u64::from(b.abs_diff(end_b));
        // Evaluate the Bresenham pixel at each visible major-axis position.
        for pos in
            i64::from(a.min(end_a)).max(0)..=i64::from(a.max(end_a)).min(i64::from(limit) - 1)
        {
            let step = pos.abs_diff(a.into());
            let offset = ((step * minor + major / 2) / major) as i64;
            let side = i64::from(b) + if end_b >= b { offset } else { -offset };
            let (px, py) = if steep { (side, pos) } else { (pos, side) };
            self.span(px, py, 1, 1, color);
        }
    }
    pub fn circle(&mut self, cx: i32, cy: i32, r: i32, color: u32, filled: bool) {
        let (cx, cy, r) = (i64::from(cx), i64::from(cy), i64::from(r));
        for dy in (-r).max(-cy)..=r.min(i64::from(self.height) - 1 - cy) {
            let outer = (r * r - dy * dy).isqrt();
            if filled || dy.abs() >= r {
                self.span(cx - outer, cy + dy, 2 * outer + 1, 1, color);
            } else {
                let inner = ((r - 1) * (r - 1) - dy * dy).isqrt();
                self.span(cx - outer, cy + dy, outer - inner, 1, color);
                self.span(cx + inner + 1, cy + dy, outer - inner, 1, color);
            }
        }
    }
    pub fn image(&mut self, image: &Image, x: i32, y: i32) {
        let (x, y) = (i64::from(x), i64::from(y));
        for sy in (-y).max(0)..i64::from(image.height).min(i64::from(self.height) - y) {
            for sx in (-x).max(0)..i64::from(image.width).min(i64::from(self.width) - x) {
                let src = (sy * i64::from(image.width) + sx) as usize * 4;
                let dst = ((sy + y) * i64::from(self.width) + sx + x) as usize * 4;
                blend_pixel(&mut self.pixels[dst..dst + 4], &image.pixels[src..src + 4]);
            }
        }
    }

    /// Scale to fill the destination rectangle, cropping equally on opposite sides.
    pub fn image_cover(&mut self, image: &Image, x: i32, y: i32, width: i32, height: i32) {
        if width <= 0 || height <= 0 || image.width == 0 || image.height == 0 {
            return;
        }
        if width as u32 == image.width && height as u32 == image.height {
            self.image(image, x, y);
            return;
        }

        let (x, y, width, height) = (
            i64::from(x),
            i64::from(y),
            i64::from(width),
            i64::from(height),
        );
        let (source_width, source_height) = (f64::from(image.width), f64::from(image.height));
        let scale = (width as f64 / source_width).max(height as f64 / source_height);
        let crop_x = (source_width - width as f64 / scale) / 2.0;
        let crop_y = (source_height - height as f64 / scale) / 2.0;
        let sample =
            |offset, crop, limit| (((offset as f64 + 0.5) / scale + crop) as u32).min(limit);

        for dy in y.max(0)..(y + height).min(i64::from(self.height)) {
            let sy = sample(dy - y, crop_y, image.height - 1) as usize;
            let src_row = sy * image.width as usize;
            let dst_row = dy as usize * self.width as usize;
            for dx in x.max(0)..(x + width).min(i64::from(self.width)) {
                let sx = sample(dx - x, crop_x, image.width - 1) as usize;
                let src = (src_row + sx) * 4;
                let dst = (dst_row + dx as usize) * 4;
                blend_pixel(&mut self.pixels[dst..dst + 4], &image.pixels[src..src + 4]);
            }
        }
    }
}
fn blend_pixel(destination: &mut [u8], source: &[u8]) {
    let alpha = u32::from(source[3]);
    for (back, &front) in destination[..3].iter_mut().zip(&source[..3]) {
        let value =
            (u32::from(front) * alpha + 127) / 255 + ((u32::from(*back) * (256 - alpha)) >> 8);
        *back = value as u8;
    }
}
fn rgba(color: u32) -> [u8; 4] {
    [(color >> 16) as u8, (color >> 8) as u8, color as u8, 255]
}
fn byte_len(w: u32, h: u32) -> Option<usize> {
    (w as usize).checked_mul(h as usize)?.checked_mul(4)
}
pub struct Image {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}
impl Image {
    /// Construct from straight-alpha RGBA8 data in row-major order.
    pub fn new(width: u32, height: u32, pixels: Vec<u8>) -> Option<Self> {
        (byte_len(width, height) == Some(pixels.len())).then_some(Self {
            width,
            height,
            pixels,
        })
    }
}
