//! Shared Home Assistant snapshots. The player only reads memory.
use anyhow::{ensure, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, Weak},
    time::Duration,
};
use url::Url;

#[derive(Default)]
struct Snapshot {
    revision: u64,
    value: Option<Arc<Value>>,
}
type Entry = Arc<Mutex<Snapshot>>;
static ENTRIES: LazyLock<Mutex<HashMap<String, Weak<Mutex<Snapshot>>>>> =
    LazyLock::new(Default::default);

#[derive(Default)]
pub struct Requests {
    watched: HashMap<String, (Entry, u64)>,
    drawn: Option<std::collections::HashSet<String>>,
    pinned: std::collections::HashSet<String>,
}
impl Requests {
    pub fn changed(&mut self) -> bool {
        let mut changed = false;
        for (entry, seen) in self.watched.values_mut() {
            let revision = entry.lock().unwrap().revision;
            changed |= *seen != revision;
            *seen = revision;
        }
        changed
    }
    pub fn get(&mut self, provider: &str, id: &str) -> Option<Arc<Value>> {
        if provider != "home_assistant" || !valid_id(id) {
            return None;
        }
        if !self.watched.contains_key(id) {
            if self.watched.len() >= 32 {
                return None;
            }
            let client = CLIENT.as_ref()?;
            let mut entries = ENTRIES.lock().unwrap();
            entries.retain(|_, e| e.strong_count() > 0);
            let entry = match entries.get(id).and_then(Weak::upgrade) {
                Some(entry) => entry,
                None => {
                    if entries.len() >= 64 {
                        return None;
                    }
                    let entry = Entry::default();
                    let weak = Arc::downgrade(&entry);
                    entries.insert(id.to_owned(), weak.clone());
                    let key = id.to_owned();
                    std::thread::spawn(move || client.poll(&key, weak));
                    entry
                }
            };
            self.watched.insert(id.to_owned(), (entry, 0));
        }
        if let Some(drawn) = &mut self.drawn {
            drawn.insert(id.to_owned());
        } else {
            self.pinned.insert(id.to_owned());
        }
        let (entry, seen) = self.watched.get_mut(id)?;
        let snapshot = entry.lock().unwrap();
        *seen = snapshot.revision;
        snapshot.value.clone()
    }
    pub fn begin_draw(&mut self) {
        self.drawn = Some(Default::default());
    }
    pub fn end_draw(&mut self) {
        if let Some(drawn) = self.drawn.take() {
            self.watched
                .retain(|key, _| drawn.contains(key) || self.pinned.contains(key));
        }
    }
}
fn valid_id(id: &str) -> bool {
    id.len() <= 255
        && id.split_once('.').is_some_and(|(domain, key)| {
            [domain, key].iter().all(|s| {
                !s.is_empty()
                    && s.bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            })
        })
}
struct Client {
    base: Url,
    auth: String,
    http: ureq::Agent,
}
static CLIENT: LazyLock<Option<Client>> = LazyLock::new(|| {
    let base = Url::parse(&std::env::var("PAPG_HA_URL").ok()?).ok()?;
    let auth = format!("Bearer {}", std::env::var("PAPG_HA_TOKEN").ok()?);
    Some(Client {
        base,
        auth,
        http: ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(6)))
            .max_redirects(0)
            .build()
            .into(),
    })
});
fn publish(entry: &Entry, value: Option<Value>) {
    let mut snapshot = entry.lock().unwrap();
    if snapshot.value.as_deref() != value.as_ref() {
        snapshot.value = value.map(Arc::new);
        snapshot.revision += 1;
    }
}
impl Client {
    fn poll(&self, id: &str, weak: Weak<Mutex<Snapshot>>) {
        let mut artwork = None::<((String, Value, Value), String)>;
        while let Some(entry) = weak.upgrade() {
            match self.fetch(id) {
                Ok((mut value, Some(path))) => {
                    let identity = (
                        path.clone(),
                        value["current_song"].clone(),
                        value["current_artist"].clone(),
                    );
                    if artwork.as_ref().is_none_or(|(key, _)| key != &identity) {
                        publish(&entry, Some(value.clone()));
                        artwork = self.art(&path).ok().map(|data| (identity, data));
                    }
                    if let Some((_, encoded)) = &artwork {
                        value["b64_artwork"] = json!(encoded);
                    }
                    publish(&entry, Some(value));
                }
                Ok((value, None)) => {
                    artwork = None;
                    publish(&entry, Some(value));
                }
                Err(_) => publish(&entry, None),
            }
            drop(entry);
            std::thread::sleep(Duration::from_secs(5));
        }
    }
    fn art(&self, path: &str) -> Result<String> {
        let url = self.base.join(path)?;
        ensure!(
            matches!(url.scheme(), "https" | "http"),
            "Invalid artwork URL"
        );
        let mut req = self.http.get(url.as_str());
        if url.origin() == self.base.origin() {
            req = req.header("Authorization", &self.auth);
        }
        let bytes = req
            .call()?
            .body_mut()
            .with_config()
            .limit(6 << 20)
            .read_to_vec()?;
        image::load_from_memory(&bytes)?;
        Ok(STANDARD.encode(bytes))
    }
    fn fetch(&self, id: &str) -> Result<(Value, Option<String>)> {
        if id.starts_with("todo.") {
            let url = self
                .base
                .join("/api/services/todo/get_items?return_response")?;
            let reply: Value = self
                .http
                .post(url.as_str())
                .header("Authorization", &self.auth)
                .send_json(json!({"entity_id":id,"status":"needs_action"}))?
                .body_mut()
                .read_json()?;
            let items = reply["service_response"][id]["items"]
                .as_array()
                .ok_or_else(|| anyhow::anyhow!("Missing items"))?;
            return Ok((
                Value::Array(
                    items
                        .iter()
                        .map(|i| json!({"uid":i["uid"],"summary":i["summary"]}))
                        .collect(),
                ),
                None,
            ));
        }
        let url = self.base.join(&format!("/api/states/{id}"))?;
        let reply: Value = self
            .http
            .get(url.as_str())
            .header("Authorization", &self.auth)
            .call()?
            .body_mut()
            .read_json()?;
        let state = reply["state"].as_str().unwrap_or("");
        ensure!(
            !matches!(state, "" | "unknown" | "unavailable"),
            "Unavailable state"
        );
        if !id.starts_with("media_player.") {
            return Ok((json!(state), None));
        }
        let a = &reply["attributes"];
        let mut media = json!({"current_state":state});
        for (key, field) in [
            ("current_song", "media_title"),
            ("current_artist", "media_artist"),
            ("song_duration", "media_duration"),
            ("current_position", "media_position"),
        ] {
            if !a[field].is_null() {
                media[key] = a[field].clone();
            }
        }
        if state == "playing" {
            if let (Some(pos), Some(at)) = (
                media["current_position"].as_f64(),
                a["media_position_updated_at"]
                    .as_str()
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()),
            ) {
                let elapsed = (chrono::Utc::now() - at.to_utc()).num_seconds().max(0) as f64;
                media["current_position"] =
                    json!((pos + elapsed).min(media["song_duration"].as_f64().unwrap_or(f64::MAX)));
            }
        }
        Ok((media, a["entity_picture"].as_str().map(str::to_owned)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_refresh_invalidates_the_previous_snapshot() {
        let entry = Entry::default();
        let mut requests = Requests::default();
        requests
            .watched
            .insert("todo.shopping".into(), (entry.clone(), 0));
        publish(&entry, Some(json!([])));
        assert!(requests.changed());
        assert_eq!(
            requests.get("home_assistant", "todo.shopping").as_deref(),
            Some(&json!([]))
        );
        publish(&entry, Some(json!([])));
        assert!(!requests.changed());
        publish(&entry, None);
        assert!(requests.changed());
        assert!(requests.get("home_assistant", "todo.shopping").is_none());
    }
}
