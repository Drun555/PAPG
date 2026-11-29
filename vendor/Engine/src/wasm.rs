//! Worker ABI. Handles are indexes within one instance. Rust owns all buffers.
use super::*;
use std::cell::RefCell;
#[derive(Default)]
struct Renderer {
    screens: Vec<Canvas>,
    images: Vec<Image>,
    scratch: Vec<u8>,
}
thread_local! {static STATE:RefCell<Renderer>=RefCell::new(Renderer::default());}
fn screen(index: usize, f: impl FnOnce(&mut Canvas)) {
    STATE.with_borrow_mut(|s| f(&mut s.screens[index]))
}
fn font(id: u32) -> &'static Font {
    match id {
        0 => &FIXED,
        1 => &BOLD,
        2 => &SPLEEN,
        _ => panic!("unknown font"),
    }
}
#[no_mangle]
pub extern "C" fn begin_frame(index: usize, w: u32, h: u32) {
    STATE.with_borrow_mut(|s| {
        if index == s.screens.len() {
            s.screens.push(Canvas::new(w, h));
            return;
        }
        let canvas = &mut s.screens[index];
        if (w, h) != (canvas.width, canvas.height) {
            *canvas = Canvas::new(w, h)
        } else {
            canvas.clear(0)
        }
    })
}
#[no_mangle]
pub extern "C" fn pixels(index: usize) -> *const u8 {
    STATE.with_borrow(|s| s.screens[index].rgba().as_ptr())
}
#[no_mangle]
pub extern "C" fn scratch(len: usize) -> *mut u8 {
    STATE.with_borrow_mut(|s| {
        s.scratch.resize(len, 0);
        s.scratch.as_mut_ptr()
    })
}
#[no_mangle]
pub extern "C" fn clear(i: usize, color: u32) {
    screen(i, |c| c.clear(color))
}
#[no_mangle]
pub extern "C" fn pixel(i: usize, x: i32, y: i32, color: u32) {
    screen(i, |c| c.pixel(x, y, color))
}
#[no_mangle]
pub extern "C" fn line(i: usize, x: i32, y: i32, ex: i32, ey: i32, color: u32) {
    screen(i, |c| c.line(x, y, ex, ey, color))
}
#[no_mangle]
pub extern "C" fn rect(i: usize, x: i32, y: i32, w: i32, h: i32, color: u32) {
    screen(i, |c| c.rect(x, y, w, h, color))
}
#[no_mangle]
pub extern "C" fn fill_rect(i: usize, x: i32, y: i32, w: i32, h: i32, color: u32) {
    screen(i, |c| c.fill_rect(x, y, w, h, color))
}
#[no_mangle]
pub extern "C" fn circle(i: usize, x: i32, y: i32, r: i32, color: u32) {
    screen(i, |c| c.circle(x, y, r, color, false))
}
#[no_mangle]
pub extern "C" fn fill_circle(i: usize, x: i32, y: i32, r: i32, color: u32) {
    screen(i, |c| c.circle(x, y, r, color, true))
}
#[no_mangle]
pub extern "C" fn register_image(id: usize, width: u32, height: u32) {
    STATE.with_borrow_mut(|s| {
        let image =
            Image::new(width, height, std::mem::take(&mut s.scratch)).expect("RGBA image length");
        if id == s.images.len() {
            s.images.push(image)
        } else {
            s.images[id] = image
        }
    })
}
#[no_mangle]
pub extern "C" fn image(i: usize, id: usize, x: i32, y: i32) {
    STATE.with_borrow_mut(|s| s.screens[i].image(&s.images[id], x, y))
}
#[no_mangle]
pub extern "C" fn image_cover(i: usize, id: usize, x: i32, y: i32, width: i32, height: i32) {
    STATE.with_borrow_mut(|s| s.screens[i].image_cover(&s.images[id], x, y, width, height))
}
#[no_mangle]
pub extern "C" fn text(i: usize, x: i32, y: i32, id: u32, scale: u32, color: u32, center: bool) {
    STATE.with_borrow_mut(|s| {
        let text = std::str::from_utf8(&s.scratch).unwrap();
        s.screens[i].text(text, (x, y), font(id), scale, color, center);
    })
}
#[no_mangle]
pub extern "C" fn measure_text(id: u32, scale: u32) -> *const u8 {
    STATE.with_borrow_mut(|s| {
        let (width, height) = font(id).measure(std::str::from_utf8(&s.scratch).unwrap(), scale);
        s.scratch.clear();
        s.scratch.extend_from_slice(&(width as f64).to_le_bytes());
        s.scratch.extend_from_slice(&(height as f64).to_le_bytes());
        s.scratch.as_ptr()
    })
}
