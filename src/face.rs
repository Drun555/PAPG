use anyhow::{ensure, Result};
use chrono::{Datelike, Local, Timelike};
use mlua::{Function, Lua, LuaSerdeExt, Table};
use papg_engine::{Canvas, Font, Image, LUA_RUNTIME};
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    fs::File,
    io::Read,
    rc::Rc,
    time::{Duration, Instant},
};

type Surface = Rc<RefCell<Canvas>>;

fn clockface_lua(source: String) -> Result<(Lua, Rc<Cell<Instant>>)> {
    let lua = Lua::new();
    lua.set_memory_limit(32 << 20)?;
    let deadline = Rc::new(Cell::new(Instant::now()));
    let timer = deadline.clone();
    lua.set_hook(
        mlua::HookTriggers::new().every_nth_instruction(10000),
        move |_, _| {
            if timer.get().elapsed() > Duration::from_secs(1) {
                Err(mlua::Error::runtime("Clockface execution timed out"))
            } else {
                Ok(mlua::VmState::Continue)
            }
        },
    )?;
    lua.globals().set("source", source)?;
    Ok((lua, deadline))
}

pub fn source_version(source: String) -> Result<Option<String>> {
    let (lua, _) = clockface_lua(source)?;
    let spec: Table = lua.load(LUA_RUNTIME).eval()?;
    Ok(spec.get("version")?)
}

fn color(s: String) -> mlua::Result<u32> {
    s.strip_prefix('#')
        .filter(|s| s.len() == 6)
        .and_then(|s| u32::from_str_radix(s, 16).ok())
        .ok_or_else(|| mlua::Error::runtime("Expected #RRGGBB"))
}
fn font(opts: &Option<Table>) -> mlua::Result<(&'static Font, u32)> {
    let name = opts
        .as_ref()
        .map(|t| t.get::<Option<String>>("font"))
        .transpose()?
        .flatten();
    let scale = opts
        .as_ref()
        .map(|t| t.get::<Option<u32>>("scale"))
        .transpose()?
        .flatten()
        .unwrap_or(1);
    Ok((
        Font::named(name.as_deref().unwrap_or("fixed-5x7"))
            .ok_or_else(|| mlua::Error::runtime("Unknown font"))?,
        scale,
    ))
}
fn paint(
    lua: &Lua,
    s: Surface,
    images: Rc<RefCell<HashMap<String, Image>>>,
) -> mlua::Result<Table> {
    let p = lua.create_table()?;
    macro_rules! draw {
        ($name:literal,$args:pat,$ty:ty,$c:ident,$body:expr) => {{
            let surface = s.clone();
            p.set(
                $name,
                lua.create_function(move |_, $args: $ty| {
                    let mut $c = surface.borrow_mut();
                    $body;
                    Ok(())
                })?,
            )?;
        }};
    }
    draw!("clear", v, String, c, c.clear(color(v)?));
    draw!(
        "pixel",
        (x, y, v),
        (i32, i32, String),
        c,
        c.pixel(x, y, color(v)?)
    );
    draw!(
        "line",
        (x, y, w, h, v),
        (i32, i32, i32, i32, String),
        c,
        c.line(x, y, w, h, color(v)?)
    );
    draw!(
        "fill_rect",
        (x, y, w, h, v),
        (i32, i32, i32, i32, String),
        c,
        c.fill_rect(x, y, w, h, color(v)?)
    );
    draw!(
        "rect",
        (x, y, w, h, v),
        (i32, i32, i32, i32, String),
        c,
        c.rect(x, y, w, h, color(v)?)
    );
    draw!(
        "circle",
        (x, y, r, v),
        (i32, i32, i32, String),
        c,
        c.circle(x, y, r, color(v)?, false)
    );
    draw!(
        "fill_circle",
        (x, y, r, v),
        (i32, i32, i32, String),
        c,
        c.circle(x, y, r, color(v)?, true)
    );
    let mut inline = None::<(String, Image)>;
    let surface = s.clone();
    p.set(
        "image",
        lua.create_function_mut(
            move |_,
                  (resource, x, y, width, height): (
                mlua::Value,
                i32,
                i32,
                Option<i32>,
                Option<i32>,
            )| {
                let size = match (width, height) {
                    (None, None) => None,
                    (Some(w), Some(h)) if w > 0 && h > 0 => Some((w, h)),
                    _ => {
                        return Err(mlua::Error::runtime(
                            "Image size requires positive width and height",
                        ))
                    }
                };
                let draw = |image: &Image| {
                    let mut canvas = surface.borrow_mut();
                    if let Some((w, h)) = size {
                        canvas.image_cover(image, x, y, w, h);
                    } else {
                        canvas.image(image, x, y);
                    }
                };
                match resource {
                    mlua::Value::Table(t) => {
                        use base64::Engine;
                        let encoded: String = t.get("base64")?;
                        if inline.as_ref().is_none_or(|(key, _)| key != &encoded) {
                            if encoded.len() > 8 * 1024 * 1024 {
                                return Err(mlua::Error::runtime("Image too large"));
                            }
                            let bytes = base64::engine::general_purpose::STANDARD
                                .decode(&encoded)
                                .map_err(mlua::Error::external)?;
                            inline =
                                Some((encoded, decode(&bytes).map_err(mlua::Error::external)?));
                        }
                        draw(&inline.as_ref().unwrap().1);
                    }
                    mlua::Value::String(id) => {
                        let images = images.borrow();
                        let im = images
                            .get(id.to_str()?.trim_start_matches("./"))
                            .ok_or_else(|| mlua::Error::runtime("Unknown image"))?;
                        draw(im);
                    }
                    _ => return Err(mlua::Error::runtime("Expected image resource")),
                }
                Ok(())
            },
        )?,
    )?;
    draw!(
        "text",
        (text, x, y, opts),
        (String, i32, i32, Option<Table>),
        c,
        {
            let (f, scale) = font(&opts)?;
            let v = opts
                .as_ref()
                .map(|t| t.get::<Option<String>>("color"))
                .transpose()?
                .flatten()
                .unwrap_or("#ffffff".into());
            c.text(
                &text,
                (x, y),
                f,
                scale,
                color(v)?,
                opts.as_ref()
                    .map(|t| t.get::<Option<String>>("anchor"))
                    .transpose()?
                    .flatten()
                    .as_deref()
                    == Some("center"),
            );
        }
    );
    p.set(
        "measure_text",
        lua.create_function(|_, (text, opts): (String, Option<Table>)| {
            let (f, scale) = font(&opts)?;
            Ok(f.measure(&text, scale))
        })?,
    )?;
    Ok(p)
}
#[derive(Clone)]
struct Settings {
    path: Option<std::path::PathBuf>,
    data: Rc<RefCell<Value>>,
}
impl Settings {
    fn load(instance: Option<&str>, name: &str) -> Result<Self> {
        let path = instance.map(|i| {
            std::path::Path::new("state")
                .join(i)
                .join(format!("{name}.json"))
        });
        let data = match &path {
            Some(p) if p.exists() => serde_json::from_slice(&std::fs::read(p)?)?,
            _ => json!({"inputs":{},"store":{}}),
        };
        Ok(Self {
            path,
            data: Rc::new(RefCell::new(data)),
        })
    }
    fn set(&self, section: &str, key: &str, value: Value) -> Result<()> {
        let mut data = self.data.borrow_mut();
        data[section][key] = value;
        if let Some(p) = &self.path {
            std::fs::create_dir_all(p.parent().unwrap())?;
            let tmp = p.with_extension("tmp");
            std::fs::write(&tmp, serde_json::to_vec(&*data)?)?;
            std::fs::rename(tmp, p)?;
        }
        Ok(())
    }
}
pub struct Face {
    pub data: Rc<RefCell<crate::data::Requests>>,
    settings: Settings,
    lua: Lua,
    surface: Surface,
    images: Rc<RefCell<HashMap<String, Image>>>,
    pub inputs: Value,
    pub controls: Value,
    pub fps: f64,
    pub request: Rc<Cell<Option<Instant>>>,
    frame: u64,
    start: Instant,
    output: (u32, u32),
}
impl Face {
    pub fn open(name: &str, output: (u32, u32), instance: Option<&str>) -> Result<Self> {
        ensure!(
            std::path::Path::new(name)
                .file_name()
                .and_then(|s| s.to_str())
                == Some(name)
                && name.to_lowercase().ends_with(".zip"),
            "Invalid archive name"
        );
        let file = File::open(std::path::Path::new("clockfaces").join(name))?;
        Self::open_archive(name, output, instance, file)
    }

    pub fn open_archive(
        name: &str,
        output: (u32, u32),
        instance: Option<&str>,
        file: File,
    ) -> Result<Self> {
        let mut archive = zip::ZipArchive::new(file)?;
        let mut source = String::new();
        archive
            .by_name("clockface.lua")?
            .take(2_000_000)
            .read_to_string(&mut source)?;
        let images = Rc::new(RefCell::new(HashMap::new()));
        for i in 0..archive.len() {
            let entry = archive.by_index(i)?;
            let path = entry.name().to_owned();
            if image::ImageFormat::from_path(&path).is_ok() {
                let mut data = vec![];
                entry.take(16_000_000).read_to_end(&mut data)?;
                images.borrow_mut().insert(path, decode(&data)?);
            }
        }
        let (lua, deadline) = clockface_lua(source)?;
        let g = lua.globals();
        g.set(
            "reset_timer",
            lua.create_function(move |_, ()| {
                deadline.set(Instant::now());
                Ok(())
            })?,
        )?;
        let data = Rc::new(RefCell::new(crate::data::Requests::default()));
        let reader = data.clone();
        g.set(
            "get_data",
            lua.create_function(move |lua, (provider, id, seconds): (String, String, f64)| {
                let interval = Duration::try_from_secs_f64(seconds)
                    .unwrap_or(Duration::MAX)
                    .max(Duration::from_nanos(1));
                match reader.borrow_mut().get(&provider, &id, interval) {
                    Some(value) => lua.to_value(&*value),
                    None => Ok(mlua::Value::Nil),
                }
            })?,
        )?;
        let settings = Settings::load(instance, name)?;
        let saved = lua.create_table()?;
        for (k, v) in settings.data.borrow()["store"]
            .as_object()
            .into_iter()
            .flatten()
        {
            if !v.is_null() {
                saved.set(k.as_str(), lua.to_value(v)?)?;
            }
        }
        g.set("saved", saved)?;
        let store = settings.clone();
        g.set(
            "persist",
            lua.create_function(move |lua, (k, v): (String, mlua::Value)| {
                store
                    .set("store", &k, lua.from_value(v)?)
                    .map_err(mlua::Error::external)
            })?,
        )?;
        let request = Rc::new(Cell::new(None::<Instant>));
        let req = request.clone();
        g.set(
            "request",
            lua.create_function(move |_, ms: f64| {
                let t = Instant::now() + Duration::from_millis(ms.clamp(0., 86400000.) as u64);
                req.set(Some(req.get().map_or(t, |old| old.min(t))));
                Ok(())
            })?,
        )?;
        let spec: Table = lua.load(LUA_RUNTIME).eval()?;
        ensure!(
            spec.get::<usize>("displays")? == 1,
            "This face requires multiple simultaneous displays"
        );
        let size = if let Some(t) = spec.get::<Option<Table>>("canvas")? {
            (t.get("width")?, t.get("height")?)
        } else {
            output
        };
        ensure!(
            size.0 <= output.0 && size.1 <= output.1,
            "Canvas exceeds display"
        );
        let surface = Rc::new(RefCell::new(Canvas::new(size.0, size.1)));
        let paints = lua.create_table()?;
        paints.set(1, paint(&lua, surface.clone(), images.clone())?)?;
        g.set("paints", paints)?;
        let mut inputs = json!({});
        let mut controls = vec![];
        for item in spec.get::<Table>("inputs")?.sequence_values::<Table>() {
            let v: Value = lua.from_value(mlua::Value::Table(item?))?;
            if let Some(id) = v["id"].as_str() {
                if v["type"] == "select" || v["type"] == "text" {
                    inputs[id] = v
                        .get("default")
                        .or_else(|| v["options"].get(0))
                        .cloned()
                        .unwrap_or(json!(""));
                }
            }
            let id = v["id"].as_str().unwrap();
            if let Some(saved) = settings.data.borrow()["inputs"].get(id) {
                match v["type"].as_str() {
                    Some("text") if saved.is_string() => inputs[id] = saved.clone(),
                    Some("select")
                        if v["options"].as_array().is_some_and(|o| o.contains(saved)) =>
                    {
                        inputs[id] = saved.clone()
                    }
                    Some("file") => {
                        use base64::Engine;
                        let bytes = base64::engine::general_purpose::STANDARD
                            .decode(saved.as_str().unwrap_or(""))?;
                        let key = format!("@input/{id}");
                        images.borrow_mut().insert(key.clone(), decode(&bytes)?);
                        inputs[id] = json!(key);
                    }
                    _ => {}
                }
            }
            controls.push(v);
        }
        let fps = spec.get::<Option<f64>>("fps")?.unwrap_or(1.);
        let mut face = Self {
            data,
            settings,
            lua,
            surface,
            images,
            inputs,
            controls: json!(controls),
            fps,
            request,
            frame: 0,
            start: Instant::now(),
            output,
        };
        face.call("init", "")?;
        Ok(face)
    }
    pub fn input(&mut self, id: &str, value: &Value) -> Result<()> {
        let c = self
            .controls
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == id)
            .ok_or_else(|| anyhow::anyhow!("Unknown input"))?;
        match c["type"].as_str() {
            Some("button") => {}
            Some("file") => {
                use base64::Engine;
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(value.as_str().unwrap_or(""))?;
                let key = format!("@input/{id}");
                self.images
                    .borrow_mut()
                    .insert(key.clone(), decode(&bytes)?);
                self.inputs[id] = json!(key);
            }
            Some("select") => {
                ensure!(
                    c["options"].as_array().is_some_and(|v| v.contains(value)),
                    "Unknown option"
                );
                self.inputs[id] = value.clone()
            }
            _ => {
                ensure!(value.is_string(), "Expected text");
                self.inputs[id] = value.clone()
            }
        }
        if c["type"] != "button" {
            self.settings.set("inputs", id, value.clone())?;
        }
        self.call("on_input", id)
    }
    fn call(&mut self, name: &str, id: &str) -> Result<()> {
        self.call_at(name, id, Duration::ZERO)
    }
    fn call_at(&mut self, name: &str, id: &str, lead: Duration) -> Result<()> {
        let now = Local::now() + chrono::Duration::from_std(lead)?;
        let c = self.surface.borrow();
        let ctx = json!({
            "width": c.width(), "height": c.height(),
            "elapsed_ms": (self.start.elapsed() + lead).as_millis() as u64,
            "frame_count": self.frame, "inputs": self.inputs,
            "time": {
                "hour": now.hour(), "min": now.minute(), "sec": now.second(),
                "year": now.year(), "month": now.month(), "day": now.day(),
                "timestamp": now.timestamp(),
            }
        });
        drop(c);
        self.lua
            .globals()
            .get::<Function>("reset_timer")?
            .call::<()>(())?;
        self.lua
            .globals()
            .get::<Function>("dispatch")?
            .call::<()>((name, self.lua.to_value(&ctx)?, id))?;
        Ok(())
    }
    pub fn draw_at(&mut self, lead: Duration) -> Result<Vec<u8>> {
        self.surface.borrow_mut().clear(0);
        self.data.borrow_mut().begin_draw();
        let result = self.call_at("draw", "", lead);
        self.data.borrow_mut().end_draw();
        result?;
        self.frame += 1;
        let c = self.surface.borrow();
        let (w, h) = self.output;
        let scale = (w / c.width()).min(h / c.height());
        let mut rgb = vec![0; (w * h * 3) as usize];
        for y in 0..c.height() * scale {
            for x in 0..c.width() * scale {
                let dst = ((y + (h - c.height() * scale) / 2) * w + x + (w - c.width() * scale) / 2)
                    as usize
                    * 3;
                let src = ((y / scale) * c.width() + x / scale) as usize * 4;
                rgb[dst..dst + 3].copy_from_slice(&c.rgba()[src..src + 3]);
            }
        }
        Ok(rgb)
    }
}
impl Drop for Face {
    fn drop(&mut self) {
        let _ = self.call("destroy", "");
    }
}
fn decode(data: &[u8]) -> Result<Image> {
    let im = image::load_from_memory(data)?.into_rgba8();
    Ok(Image::new(im.width(), im.height(), im.into_raw()).unwrap())
}
