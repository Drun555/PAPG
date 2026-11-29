mod data;
mod face;
mod platform;
mod player;
use anyhow::{ensure, Context, Result};
use player::Player;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap, fs, io, io::Read, net::IpAddr, path::Path, sync::Arc, time::SystemTime,
};
use tiny_http::{Header, Request, Response, Server};

const MAX_ARCHIVE: u64 = 32 << 20;
const MAX_SOURCE: u64 = 2_000_000;

struct InstalledClockface {
    stamp: (SystemTime, u64),
    version: Option<String>,
}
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
    clockface_versions: BTreeMap<String, InstalledClockface>,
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
                let mut faces = BTreeMap::new();
                for e in fs::read_dir("clockfaces")? {
                    let e = e?;
                    if e.file_type()?.is_file()
                        && e.path()
                            .extension()
                            .is_some_and(|s| s.eq_ignore_ascii_case("zip"))
                    {
                        let name = e.file_name().to_string_lossy().into_owned();
                        let metadata = e.metadata()?;
                        let stamp = (metadata.modified()?, metadata.len());
                        let cached = self.clockface_versions.get(&name);
                        let version =
                            if let Some(entry) = cached.filter(|entry| entry.stamp == stamp) {
                                entry.version.clone()
                            } else {
                                let version = fs::File::open(e.path())
                                    .ok()
                                    .and_then(|file| archive_version(file).ok().flatten());
                                self.clockface_versions.insert(
                                    name.clone(),
                                    InstalledClockface {
                                        stamp,
                                        version: version.clone(),
                                    },
                                );
                                version
                            };
                        faces.insert(name, version);
                    }
                }
                self.clockface_versions
                    .retain(|name, _| faces.contains_key(name));
                let names: Vec<_> = faces.keys().collect();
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
                    json!({"settings":self.settings.public(),"devices":self.devices,"platforms":platform::PLATFORMS,"clockfaces":names,"clockfaceVersions":faces,"displays":displays}),
                )
            }
            "/api/clockfaces/delete" => {
                let name = body["name"].as_str().context("Missing archive name")?;
                validate_archive_name(name)?;
                let path = Path::new("clockfaces").join(name);
                if let Some(expected) = body["version"].as_str() {
                    ensure!(
                        archive_version(fs::File::open(&path)?)?.as_deref() == Some(expected),
                        "The installed ZIP has changed"
                    );
                }
                fs::remove_file(path).context("Could not delete the installed ZIP")?;
                Ok(self.clockface_changed(name, "clear_face"))
            }
            "/api/thumbnail" => {
                use base64::Engine;
                let name = body["name"].as_str().context("Missing name")?;
                let png = clockface_thumbnail(name)?;
                Ok(json!(base64::engine::general_purpose::STANDARD.encode(png)))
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

    fn clockface_changed(&mut self, name: &str, op: &str) -> Value {
        self.clockface_versions.remove(name);
        let mut errors = Vec::new();
        for (device, displays) in &self.players {
            for (index, player) in displays.iter().enumerate() {
                let active = player.view.lock().unwrap()["face"] == name;
                if active {
                    if let Err(error) = player.action(json!({"op": op, "face": name})) {
                        errors.push(format!("{device}, display {}: {error}", index + 1));
                    }
                }
            }
        }
        json!({"name": name, "errors": errors})
    }
}

fn validate_archive_name(name: &str) -> Result<()> {
    ensure!(
        name.len() <= 255
            && !name.contains(['/', '\\'])
            && !name.chars().any(char::is_control)
            && Path::new(name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("zip")),
        "Invalid archive name"
    );
    Ok(())
}

fn clockface_thumbnail(name: &str) -> Result<Vec<u8>> {
    validate_archive_name(name)?;
    let file = fs::File::open(Path::new("clockfaces").join(name))?;
    let mut archive = zip::ZipArchive::new(file)?;
    match archive.by_name("preview.png") {
        Ok(preview) => {
            let mut bytes = Vec::new();
            preview.take(MAX_ARCHIVE + 1).read_to_end(&mut bytes)?;
            ensure!(bytes.len() as u64 <= MAX_ARCHIVE, "Preview exceeds 32 MiB");
            return Ok(bytes);
        }
        Err(zip::result::ZipError::FileNotFound) => (),
        Err(error) => return Err(error.into()),
    }
    let mut face = face::Face::open(name, (64, 64), None)?;
    let rgb = face.draw_at(std::time::Duration::ZERO)?;
    let image = image::RgbImage::from_raw(64, 64, rgb).context("Invalid pixels")?;
    let mut png = io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png)?;
    Ok(png.into_inner())
}

fn archive_source(file: fs::File) -> Result<String> {
    let mut archive = zip::ZipArchive::new(file).context("Invalid ZIP archive")?;
    let entry = archive
        .by_name("clockface.lua")
        .context("The ZIP must contain clockface.lua at its root")?;
    ensure!(entry.is_file(), "clockface.lua must be a file");
    let mut source = String::new();
    entry
        .take(MAX_SOURCE + 1)
        .read_to_string(&mut source)
        .context("Invalid clockface.lua")?;
    ensure!(
        source.len() as u64 <= MAX_SOURCE,
        "clockface.lua is too large"
    );
    Ok(source)
}

fn version_parts(version: &str) -> Option<[(usize, &str); 3]> {
    let mut parts = [(1, "0"); 3];
    let mut count = 0;
    for part in version.split('.') {
        if part.is_empty()
            || (part.len() > 1 && part.starts_with('0'))
            || !part.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        *parts.get_mut(count)? = (part.len(), part);
        count += 1;
    }
    (count >= 2).then_some(parts)
}

fn archive_version(file: fs::File) -> Result<Option<String>> {
    Ok(face::source_version(archive_source(file)?)?.filter(|value| version_parts(value).is_some()))
}

fn save_clockface(req: &mut Request, query: &str, update: bool, app: &mut App) -> Result<Value> {
    ensure!(
        req.headers()
            .iter()
            .any(|h| h.field.equiv("Content-Type") && h.value.as_str() == "application/zip"),
        "Expected a ZIP archive"
    );
    let fields: BTreeMap<_, _> = url::form_urlencoded::parse(query.as_bytes()).collect();
    let name = fields.get("name").context("Missing archive name")?.as_ref();
    validate_archive_name(name)?;
    let dir = Path::new("clockfaces");
    let path = dir.join(name);
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    let size = io::copy(&mut req.as_reader().take(MAX_ARCHIVE + 1), &mut file)?;
    ensure!(size <= MAX_ARCHIVE, "ZIP exceeds 32 MiB");
    let source = archive_source(file.reopen()?)?;
    if update {
        ensure!(
            fs::symlink_metadata(&path)?.is_file(),
            "Expected an installed ZIP file"
        );
        let installed =
            archive_version(fs::File::open(&path)?)?.context("Installed version is unknown")?;
        let expected = fields.get("from").context("Missing installed version")?;
        ensure!(
            &installed == expected.as_ref(),
            "The installed version has changed"
        );
        let version =
            face::source_version(source)?.context("Missing meta.version in the update")?;
        let expected = fields.get("version").context("Missing update version")?;
        ensure!(
            &version == expected.as_ref(),
            "The download version differs from the Marketplace listing"
        );
        ensure!(
            version_parts(&version).context("Invalid update version")?
                > version_parts(&installed).unwrap(),
            "The update version must be newer"
        );
        let mut active_sizes = std::collections::BTreeSet::new();
        for player in app.players.values().flatten() {
            let view = player.view.lock().unwrap();
            if view["face"] == name {
                active_sizes.insert(serde_json::from_value::<(u32, u32)>(view["size"].clone())?);
            }
        }
        for size in active_sizes {
            face::Face::open_archive(name, size, None, file.reopen()?)
                .context("The update could not start on the active display")?;
        }
        file.persist(path)?;
        return Ok(app.clockface_changed(name, "face"));
    }
    file.persist_noclobber(path).map_err(|e| {
        if e.error.kind() == io::ErrorKind::AlreadyExists {
            anyhow::anyhow!("{name} is already installed")
        } else {
            e.into()
        }
    })?;
    app.clockface_versions.remove(name);
    Ok(json!({"name": name}))
}

fn json_response(result: Result<Value>) -> Result<(u16, &'static str, Vec<u8>)> {
    let (status, value) = match result {
        Ok(value) => (200, value),
        Err(e) => (400, json!({"error": e.to_string()})),
    };
    Ok((status, "application/json", serde_json::to_vec(&value)?))
}

fn handle(mut req: Request, app: &mut App) -> Result<()> {
    let url = req.url().to_string();
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    let (status, mime, data) = match (req.method().as_str(), path) {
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
        ("POST", "/api/clockfaces/install" | "/api/clockfaces/update") => json_response(
            save_clockface(&mut req, query, path.ends_with("/update"), app),
        )?,
        ("GET", "/api/state")
        | (
            "POST",
            "/api/settings"
            | "/api/action"
            | "/api/device"
            | "/api/thumbnail"
            | "/api/clockfaces/delete",
        ) => {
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
                app.route(path, body)
            })();
            json_response(r)?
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
        clockface_versions: BTreeMap::new(),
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
