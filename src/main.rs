mod data;
mod face;
mod platform;
mod player;
use anyhow::{ensure, Context, Result};
use player::Player;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, io::Read, net::IpAddr, path::Path, sync::Arc};
use tiny_http::{Header, Request, Response, Server};
#[derive(Clone, Serialize, Deserialize)]
struct Device {
    #[serde(default)]
    friendly_name: String,
    ip: IpAddr,
    platform: String,
}
struct App {
    settings: data::Settings,
    devices: Vec<Device>,
    players: BTreeMap<String, Vec<Player>>,
}
impl App {
    fn attach(&mut self, d: &Device) -> Result<()> {
        let p: Arc<dyn platform::Platform> = platform::connect(&d.platform, d.ip)?.into();
        let screens = p
            .displays()
            .into_iter()
            .enumerate()
            .map(|(i, size)| Player::new(format!("{}-{i}", d.ip), Some(p.clone()), i, size))
            .collect();
        self.players.insert(d.ip.to_string(), screens);
        Ok(())
    }
    fn route(&mut self, url: &str, body: Value) -> Result<Value> {
        match url {
            "/api/settings" => {
                self.settings.save(body)?;
                Ok(self.settings.public())
            }
            "/api/state" => {
                let mut faces = vec![];
                for e in fs::read_dir("clockfaces")? {
                    let e = e?;
                    if e.file_type()?.is_file()
                        && e.path()
                            .extension()
                            .is_some_and(|s| s.eq_ignore_ascii_case("zip"))
                    {
                        faces.push(e.file_name().to_string_lossy().to_string())
                    }
                }
                faces.sort();
                let displays: BTreeMap<_, Vec<_>> = self
                    .players
                    .iter()
                    .map(|(k, v)| {
                        (
                            k,
                            v.iter().map(|p| p.view.lock().unwrap().clone()).collect(),
                        )
                    })
                    .collect();
                Ok(
                    json!({"settings":self.settings.public(),"devices":self.devices,"platforms":platform::PLATFORMS,"clockfaces":faces,"displays":displays}),
                )
            }
            "/api/thumbnail" => {
                use base64::Engine;
                let mut face = face::Face::open(
                    body["name"].as_str().context("Missing name")?,
                    (64, 64),
                    None,
                )?;
                let rgb = face.draw_at(std::time::Duration::ZERO)?;
                let image = image::RgbImage::from_raw(64, 64, rgb).context("Invalid pixels")?;
                let mut png = std::io::Cursor::new(Vec::new());
                image.write_to(&mut png, image::ImageFormat::Png)?;
                Ok(json!(
                    base64::engine::general_purpose::STANDARD.encode(png.into_inner())
                ))
            }
            "/api/device" => {
                let d: Device = serde_json::from_value(body)?;
                ensure!(
                    platform::PLATFORMS.contains(&d.platform.as_str()),
                    "Unknown platform"
                );
                ensure!(
                    !self.devices.iter().any(|v| v.ip == d.ip),
                    "Device already exists"
                );
                let mut next = self.devices.clone();
                next.push(d.clone());
                fs::write("devices.json.tmp", serde_json::to_vec_pretty(&next)?)?;
                fs::rename("devices.json.tmp", "devices.json")?;
                self.attach(&d)?;
                self.devices = next;
                Ok(json!({}))
            }
            "/api/action" => {
                let id = body["device"].as_str().context("Missing device")?;
                let index = body["display"].as_u64().context("Missing display")? as usize;
                self.players
                    .get(id)
                    .and_then(|v| v.get(index))
                    .context("Unknown display")?
                    .action(body)?;
                Ok(json!({}))
            }
            _ => anyhow::bail!("Unknown route"),
        }
    }
}
fn handle(mut req: Request, app: &mut App) -> Result<()> {
    let url = req.url().to_string();
    let (status, mime, data) = match (req.method().as_str(), url.as_str()) {
        ("GET", "/") => (
            200,
            "text/html",
            include_bytes!("../web/index.html").to_vec(),
        ),
        ("GET", "/app.js") => (
            200,
            "text/javascript",
            include_bytes!("../web/app.min.js").to_vec(),
        ),
        ("GET", "/app.css") => (
            200,
            "text/css",
            include_bytes!("../web/app.min.css").to_vec(),
        ),
        ("GET", "/pixel.woff2") => (
            200,
            "font/woff2",
            include_bytes!("../web/pixel.woff2").to_vec(),
        ),
        ("GET", "/api/state")
        | ("POST", "/api/settings" | "/api/action" | "/api/device" | "/api/thumbnail") => {
            let r = (|| -> Result<Value> {
                let body = if req.method().as_str() == "POST" {
                    ensure!(
                        req.headers().iter().any(|h| h.field.equiv("Content-Type")
                            && h.value.as_str().split(';').next() == Some("application/json")),
                        "Expected JSON"
                    );
                    let mut b = vec![];
                    req.as_reader().take(8 << 20).read_to_end(&mut b)?;
                    serde_json::from_slice(&b)?
                } else {
                    Value::Null
                };
                app.route(&url, body)
            })();
            match r {
                Ok(v) => (200, "application/json", serde_json::to_vec(&v)?),
                Err(e) => (
                    400,
                    "application/json",
                    serde_json::to_vec(&json!({"error":e.to_string()}))?,
                ),
            }
        }
        _ => (404, "text/plain", b"Not found".to_vec()),
    };
    req.respond(
        Response::from_data(data)
            .with_status_code(status)
            .with_header(Header::from_bytes("Content-Type", mime).unwrap())
            .with_header(Header::from_bytes("Cache-Control", "no-store").unwrap()),
    )?;
    Ok(())
}
fn main() -> Result<()> {
    fs::create_dir_all("clockfaces")?;
    let devices: Vec<Device> = if Path::new("devices.json").exists() {
        serde_json::from_slice(&fs::read("devices.json")?)?
    } else {
        vec![]
    };
    let mut app = App {
        settings: data::Settings::load()?,
        devices: devices.clone(),
        players: BTreeMap::new(),
    };
    app.players.insert(
        "Preview".into(),
        vec![Player::new("Preview".into(), None, 0, (64, 64))],
    );
    if let Some(name) = app.route("/api/state", Value::Null)?["clockfaces"].get(0) {
        if let Err(e) = app.players["Preview"][0].action(json!({"op":"face","face":name})) {
            eprintln!("Preview: {e}")
        }
    }
    for d in devices {
        app.attach(&d)?;
    }
    let addr = std::env::var("PAPG_BIND").unwrap_or("127.0.0.1:8080".into());
    let server = Server::http(&addr).map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("PAPG listening on http://{addr}");
    for req in server.incoming_requests() {
        if let Err(e) = handle(req, &mut app) {
            eprintln!("{e}");
        }
    }
    Ok(())
}
