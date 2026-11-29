use papg_engine::{Canvas, Image, FIXED, SPLEEN};

// Captured from Preview's original JS renderer before the WebAssembly migration.
#[test]
fn matches_preview_rgba() {
    let mut c = Canvas::new(64, 64);
    c.clear(0x35416c);
    c.line(-12, 3, 71, 45, 0xffffa1);
    c.pixel(0, 63, 0xaabbcc);
    c.rect(-1, -3, 15, 10, 0x223344);
    c.fill_rect(22, 13, -8, -4, 0x451278);
    c.circle(27, 2, 6, 0x224567, false);
    c.circle(2, 17, 8, 0x8494ac, true);
    c.text("Ёж", (35, 45), &SPLEEN, 1, 0xffffff, true);
    let image = Image::new(2, 1, vec![180, 61, 212, 128, 0, 0, 0, 0]).unwrap();
    c.image(&image, 10, 10);
    let expected = include_bytes!("fixtures/preview-64x64.rgba");
    for (i, (actual, reference)) in c
        .rgba()
        .as_chunks::<4>()
        .0
        .iter()
        .zip(expected.as_chunks::<4>().0.iter())
        .enumerate()
    {
        assert_eq!(actual, reference, "pixel ({}, {})", i % 64, i / 64);
    }
}

#[test]
fn multiline_metrics_and_fallback() {
    assert_eq!(FIXED.measure(" Ё\r\n🌙\n", 2), (20, 42));
    let mut glyph = Canvas::new(5, 7);
    glyph.text("🌙", (0, 0), &FIXED, 1, 0xffeedd, false);
    let mut fallback = Canvas::new(5, 7);
    fallback.text("?", (0, 0), &FIXED, 1, 0xffeedd, false);
    assert_eq!(glyph.rgba(), fallback.rgba());
}

#[test]
fn clips_long_lines_in_both_directions() {
    for (start, end) in [(i32::MIN, i32::MAX), (i32::MAX, i32::MIN)] {
        let mut canvas = Canvas::new(4, 4);
        canvas.line(start, start, end, end, 0xffffff);
        for (i, p) in canvas.rgba().as_chunks::<4>().0.iter().enumerate() {
            assert_eq!(p[0], if i % 4 == i / 4 { 255 } else { 0 });
        }
    }
}

#[test]
fn image_cover_preserves_aspect_ratio_and_clips_destination() {
    let pixels = [10, 20, 30, 40, 50, 60, 70, 80]
        .into_iter()
        .flat_map(|red| [red, 0, 0, 255])
        .collect();
    let image = Image::new(4, 2, pixels).unwrap();
    let mut canvas = Canvas::new(3, 2);
    canvas.image_cover(&image, 1, 0, 2, 2);
    let reds = || canvas.rgba().iter().step_by(4).copied().collect::<Vec<_>>();
    assert_eq!(reds(), [0, 20, 30, 0, 60, 70]);

    canvas.clear(0);
    canvas.image_cover(&image, -2, 0, 8, 4);
    let reds: Vec<_> = canvas.rgba().iter().step_by(4).copied().collect();
    assert_eq!(reds, [20, 20, 30, 20, 20, 30]);
}
