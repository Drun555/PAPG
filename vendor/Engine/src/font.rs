use crate::Canvas;
pub struct Font {
    pub width: u32,
    pub height: u32,
    codes: &'static [u32],
    rows: &'static [u8],
}
include!(concat!(env!("OUT_DIR"), "/fonts.rs"));

impl Font {
    pub fn named(name: &str) -> Option<&'static Self> {
        match name {
            "fixed-5x7" => Some(&FIXED),
            "fixed-bold-6x13" => Some(&BOLD),
            "spleen-8x16" => Some(&SPLEEN),
            _ => None,
        }
    }
    pub fn measure(&self, text: &str, scale: u32) -> (i64, i64) {
        let mut columns = 0;
        let mut count = 0;
        for line in lines(text) {
            columns = columns.max(line.chars().count() as i64);
            count += 1;
        }
        (
            columns.saturating_mul(i64::from(self.width) * i64::from(scale)),
            i64::from(self.height) * i64::from(scale) * count,
        )
    }
}
fn lines(text: &str) -> impl Iterator<Item = &str> {
    let mut lines = text.split('\n').peekable();
    std::iter::from_fn(move || {
        let line = lines.next()?;
        Some(if lines.peek().is_some() {
            line.strip_suffix('\r').unwrap_or(line)
        } else {
            line
        })
    })
}
impl Canvas {
    pub fn text(
        &mut self,
        text: &str,
        position: (i32, i32),
        font: &Font,
        scale: u32,
        color: u32,
        center: bool,
    ) {
        let (mut x, mut y) = (i64::from(position.0), i64::from(position.1));
        if center {
            let (w, h) = font.measure(text, scale);
            x -= w / 2;
            y -= h / 2;
        }
        let scale = i64::from(scale);
        for line in lines(text) {
            let mut left = x;
            for ch in line.chars() {
                let glyph = font
                    .codes
                    .binary_search(&(ch as u32))
                    .unwrap_or_else(|_| font.codes.binary_search(&63).unwrap());
                let start = glyph * font.height as usize;
                for (row, bits) in font.rows[start..start + font.height as usize]
                    .iter()
                    .enumerate()
                {
                    for col in 0..font.width {
                        if bits & (128 >> col) != 0 {
                            self.span(
                                left + i64::from(col) * scale,
                                y + row as i64 * scale,
                                scale,
                                scale,
                                color,
                            );
                        }
                    }
                }
                left += i64::from(font.width) * scale;
            }
            y += i64::from(font.height) * scale;
        }
    }
}
