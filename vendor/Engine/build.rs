use std::{collections::BTreeMap, env, fmt::Write, fs, path::PathBuf};

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut declarations = String::new();
    for (name, path) in [
        ("FIXED", "misc-fixed/5x7.bdf"),
        ("BOLD", "misc-fixed/6x13B.bdf"),
        ("SPLEEN", "spleen/spleen-8x16.bdf"),
    ] {
        let path = format!("../Fonts/{path}");
        println!("cargo:rerun-if-changed={path}");
        let source = fs::read_to_string(&path).expect("read bundled BDF");
        let bounds = source
            .lines()
            .find_map(|l| l.strip_prefix("FONTBOUNDINGBOX "))
            .unwrap();
        let dims: Vec<i32> = bounds
            .split_whitespace()
            .map(|s| s.parse().unwrap())
            .collect();
        let (w, h) = (dims[0], dims[1]);
        assert!((1..=8).contains(&w) && h > 0);
        let mut glyphs = BTreeMap::new();
        for block in source.split("\nSTARTCHAR ").skip(1) {
            let field = |prefix| block.lines().find_map(|l| l.strip_prefix(prefix)).unwrap();
            let code: i32 = field("ENCODING ").parse().unwrap();
            if code < 0 {
                continue;
            }
            assert_eq!(field("BBX "), bounds);
            assert_eq!(field("DWIDTH "), format!("{w} 0"));
            let rows: Vec<_> = block
                .split_once("BITMAP\n")
                .unwrap()
                .1
                .lines()
                .take_while(|l| *l != "ENDCHAR")
                .map(|s| u8::from_str_radix(s, 16).unwrap())
                .collect();
            assert_eq!(rows.len(), h as usize);
            assert!(glyphs.insert(code, rows).is_none());
        }
        assert!(glyphs.contains_key(&63));
        let codes: Vec<_> = glyphs.keys().collect();
        fs::write(
            out.join(name),
            glyphs.values().flatten().copied().collect::<Vec<_>>(),
        )
        .unwrap();
        writeln!(declarations,"pub static {name}: Font = Font {{width:{w},height:{h},codes:&{codes:?},rows:include_bytes!(concat!(env!(\"OUT_DIR\"),\"/{name}\"))}};").unwrap();
    }
    fs::write(out.join("fonts.rs"), declarations).unwrap();
}
