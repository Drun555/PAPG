//! Shared external data snapshots. The player only reads memory.
use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use chrono::{DateTime, Local, NaiveDate, TimeDelta, TimeZone};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, Weak},
    time::{Duration, Instant},
};
use url::Url;

#[derive(Default)]
struct Snapshot {
    intervals: HashMap<u64, Duration>,
    worker: Option<std::thread::Thread>,
    revision: u64,
    value: Option<Arc<Value>>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
enum Source {
    Entity(String),
    Page(Url),
}

type Entry = Arc<Mutex<Snapshot>>;
static ENTRIES: LazyLock<Mutex<HashMap<Source, Weak<Mutex<Snapshot>>>>> =
    LazyLock::new(Default::default);

struct Watch {
    entry: Entry,
    id: u64,
    seen: u64,
}

impl Watch {
    fn new(entry: Entry) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self {
            entry,
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            seen: 0,
        }
    }

    fn read(&mut self, interval: Duration) -> Option<Arc<Value>> {
        let mut snapshot = self.entry.lock().unwrap();
        if snapshot.intervals.insert(self.id, interval) != Some(interval) {
            if let Some(worker) = &snapshot.worker {
                worker.unpark();
            }
        }
        self.seen = snapshot.revision;
        snapshot.value.clone()
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let mut snapshot = self.entry.lock().unwrap();
        snapshot.intervals.remove(&self.id);
        if let Some(worker) = &snapshot.worker {
            worker.unpark();
        }
    }
}

#[derive(Default)]
pub struct Requests {
    generation: Option<u64>,
    watched: HashMap<Source, Watch>,
    drawn: Option<std::collections::HashSet<Source>>,
    pinned: std::collections::HashSet<Source>,
}
impl Requests {
    pub fn changed(&mut self) -> bool {
        if self
            .generation
            .is_some_and(|g| g != GENERATION.load(Ordering::Acquire))
        {
            self.watched
                .retain(|source, _| matches!(source, Source::Page(_)));
            self.pinned
                .retain(|source| matches!(source, Source::Page(_)));
            self.generation = None;
            return true;
        }
        let mut changed = false;
        for watch in self.watched.values_mut() {
            let revision = watch.entry.lock().unwrap().revision;
            changed |= watch.seen != revision;
            watch.seen = revision;
        }
        changed
    }
    pub fn get(&mut self, provider: &str, id: &str, interval: Duration) -> Option<Arc<Value>> {
        let source = match provider {
            "home_assistant" if valid_id(id) => {
                self.generation
                    .get_or_insert_with(|| GENERATION.load(Ordering::Acquire));
                Source::Entity(id.to_owned())
            }
            "url" => {
                let mut url = Url::parse(id).ok()?;
                if !matches!(url.scheme(), "http" | "https") || !url.has_host() {
                    return None;
                }
                url.set_fragment(None);
                Source::Page(url)
            }
            _ => return None,
        };
        if !self.watched.contains_key(&source) {
            if self.watched.len() >= 32 {
                return None;
            }
            let current = CLIENT.lock().unwrap();
            let mut entries = ENTRIES.lock().unwrap();
            entries.retain(|_, e| e.strong_count() > 0);
            let entry = match entries.get(&source).and_then(Weak::upgrade) {
                Some(entry) => entry,
                None => {
                    if entries.len() >= 64 {
                        return None;
                    }
                    let entry = Entry::default();
                    let weak = Arc::downgrade(&entry);
                    let worker = match source.clone() {
                        Source::Entity(id) => {
                            let client = current.clone()?;
                            let mut artwork = None;
                            std::thread::spawn(move || {
                                poll(weak, |entry| client.refresh(&id, entry, &mut artwork))
                            })
                        }
                        Source::Page(url) => std::thread::spawn(move || {
                            poll(weak, |entry| {
                                publish(entry, fetch_page(&url).ok().map(Value::String));
                            })
                        }),
                    };
                    entries.insert(source.clone(), Arc::downgrade(&entry));
                    entry.lock().unwrap().worker = Some(worker.thread().clone());
                    entry
                }
            };
            self.watched.insert(source.clone(), Watch::new(entry));
        }
        if let Some(drawn) = &mut self.drawn {
            drawn.insert(source.clone());
        } else {
            self.pinned.insert(source.clone());
        }
        self.watched.get_mut(&source)?.read(interval)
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
static CLIENT: Mutex<Option<Arc<Client>>> = Mutex::new(None);
static GENERATION: AtomicU64 = AtomicU64::new(0);

#[derive(Default, Serialize, Deserialize)]
pub struct Settings {
    url: String,
    token: String,
}
impl Settings {
    pub fn load() -> Result<Self> {
        let settings: Self = match std::fs::read("home-assistant.json") {
            Ok(bytes) => serde_json::from_slice(&bytes).context("Invalid home-assistant.json")?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self {
                url: std::env::var("PAPG_HA_URL").unwrap_or_default(),
                token: std::env::var("PAPG_HA_TOKEN").unwrap_or_default(),
            },
            Err(e) => return Err(e.into()),
        };
        settings.apply();
        Ok(settings)
    }
    pub fn public(&self) -> Value {
        json!({"url":self.url,"has_token":!self.token.is_empty()})
    }
    pub fn save(&mut self, body: Value) -> Result<()> {
        use std::io::Write;
        let mut next: Self = serde_json::from_value(body)?;
        let base = Url::parse(next.url.trim()).context("Enter a valid Home Assistant URL")?;
        ensure!(
            matches!(base.scheme(), "http" | "https")
                && base.has_host()
                && base.username().is_empty()
                && base.password().is_none()
                && base.path() == "/"
                && base.query().is_none()
                && base.fragment().is_none(),
            "Enter an HTTP or HTTPS origin without credentials or a path"
        );
        next.url = base.origin().ascii_serialization();
        next.token = next.token.trim().to_owned();
        if next.token.is_empty()
            && Url::parse(&self.url).is_ok_and(|old| old.origin() == base.origin())
        {
            next.token.clone_from(&self.token);
        }
        ensure!(
            !next.token.is_empty() && next.token.bytes().all(|b| b.is_ascii_graphic()),
            "Enter a valid access token for this server"
        );
        let mut file = tempfile::NamedTempFile::new_in(".")?;
        file.write_all(&serde_json::to_vec(&next)?)?;
        file.as_file().sync_all()?;
        file.persist("home-assistant.json")?;
        next.apply();
        *self = next;
        Ok(())
    }
    fn apply(&self) {
        let mut current = CLIENT.lock().unwrap();
        *current = Url::parse(&self.url)
            .ok()
            .filter(|_| !self.token.is_empty())
            .map(|base| {
                Arc::new(Client {
                    base,
                    auth: format!("Bearer {}", self.token),
                    http: ureq::Agent::config_builder()
                        .timeout_global(Some(Duration::from_secs(6)))
                        .max_redirects(0)
                        .build()
                        .into(),
                })
            });
        ENTRIES
            .lock()
            .unwrap()
            .retain(|source, _| matches!(source, Source::Page(_)));
        GENERATION.fetch_add(1, Ordering::Release);
    }
}
fn publish(entry: &Entry, value: Option<Value>) {
    let mut snapshot = entry.lock().unwrap();
    if snapshot.value.as_deref() != value.as_ref() {
        snapshot.value = value.map(Arc::new);
        snapshot.revision += 1;
    }
}
fn fetch_page(url: &Url) -> Result<String> {
    static HTTP: LazyLock<ureq::Agent> = LazyLock::new(|| {
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(6)))
            .build()
            .into()
    });
    let mut response = HTTP.get(url.as_str()).call()?;
    ensure!(response.status().is_success(), "Unsuccessful page response");
    Ok(response
        .body_mut()
        .with_config()
        .limit(2 << 20)
        .read_to_string()?)
}
fn poll(weak: Weak<Mutex<Snapshot>>, mut refresh: impl FnMut(&Entry)) {
    let mut completed: Option<Instant> = None;
    while let Some(entry) = weak.upgrade() {
        if let Some(last) = completed {
            let interval = entry.lock().unwrap().intervals.values().copied().min();
            let Some(interval) = interval else {
                // A new subscriber may already be acquiring this entry.
                // Release it before sleeping so the final watch can expire.
                drop(entry);
                std::thread::park_timeout(Duration::from_millis(10));
                continue;
            };
            let remaining = interval.saturating_sub(last.elapsed());
            if !remaining.is_zero() {
                drop(entry);
                std::thread::park_timeout(remaining.min(Duration::from_secs(86400)));
                continue;
            }
        }
        refresh(&entry);
        completed = Some(Instant::now());
    }
}
type Artwork = Option<((String, Value, Value), String)>;

#[derive(Serialize)]
struct CalendarEvent<'a> {
    summary: &'a str,
    start_at: i64,
    end_at: i64,
    start_time: String,
    all_day: bool,
}

fn local_day_start(date: NaiveDate) -> Option<DateTime<Local>> {
    let midnight = date.and_hms_opt(0, 0, 0)?;
    // A time-zone transition can make midnight ambiguous or skip it entirely.
    (0..=1440).find_map(|minutes| {
        let time = midnight.checked_add_signed(TimeDelta::minutes(minutes))?;
        Local.from_local_datetime(&time).earliest()
    })
}

fn calendar_boundary(value: &Value) -> Option<(DateTime<Local>, bool)> {
    if let Some(date) = value["date"].as_str() {
        return Some((local_day_start(date.parse().ok()?)?, true));
    }
    let time = DateTime::parse_from_rfc3339(value["dateTime"].as_str()?).ok()?;
    Some((time.with_timezone(&Local), false))
}

fn calendar_events<'a>(
    reply: &'a [Value],
    day_start: DateTime<Local>,
    day_end: DateTime<Local>,
) -> Vec<CalendarEvent<'a>> {
    let mut events: Vec<_> = reply
        .iter()
        .filter_map(|event| {
            let (start, all_day) = calendar_boundary(&event["start"])?;
            let (end, _) = calendar_boundary(&event["end"])?;
            if start >= day_end
                || end <= day_start
                || end < start
                || (!all_day && start < day_start)
            {
                return None;
            }
            Some(CalendarEvent {
                summary: event["summary"].as_str().unwrap_or(""),
                start_at: start.timestamp(),
                end_at: end.timestamp(),
                start_time: start.format("%H:%M").to_string(),
                all_day,
            })
        })
        .collect();
    events.sort_by_key(|event| event.start_at);
    events
}

impl Client {
    fn refresh(&self, id: &str, entry: &Entry, artwork: &mut Artwork) {
        match self.fetch(id) {
            Ok((mut value, Some(path))) => {
                let identity = (
                    path.clone(),
                    value["current_song"].clone(),
                    value["current_artist"].clone(),
                );
                if artwork.as_ref().is_none_or(|(key, _)| key != &identity) {
                    publish(entry, Some(value.clone()));
                    *artwork = self.art(&path).ok().map(|data| (identity, data));
                }
                if let Some((_, encoded)) = artwork.as_ref() {
                    value["b64_artwork"] = json!(encoded);
                }
                publish(entry, Some(value));
            }
            Ok((value, None)) => {
                *artwork = None;
                publish(entry, Some(value));
            }
            Err(_) => publish(entry, None),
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
    fn calendar(&self, id: &str) -> Result<Value> {
        let date = Local::now().date_naive();
        let day_start = local_day_start(date).context("Invalid calendar start date")?;
        let day_end = date
            .succ_opt()
            .and_then(local_day_start)
            .context("Invalid calendar end date")?;
        let mut url = self.base.join(&format!("/api/calendars/{id}"))?;
        url.query_pairs_mut()
            .append_pair("start", &day_start.to_rfc3339())
            .append_pair("end", &day_end.to_rfc3339());
        let reply: Vec<Value> = self
            .http
            .get(url.as_str())
            .header("Authorization", &self.auth)
            .call()?
            .body_mut()
            .read_json()?;
        Ok(json!({"date": date.to_string(), "events": calendar_events(&reply, day_start, day_end)}))
    }
    fn fetch(&self, id: &str) -> Result<(Value, Option<String>)> {
        if id.starts_with("calendar.") {
            return Ok((self.calendar(id)?, None));
        }
        if id.starts_with("todo.") {
            let url = self
                .base
                .join("/api/services/todo/get_items?return_response")?;
            let reply: Value = self
                .http
                .post(url.as_str())
                .header("Authorization", &self.auth)
                .send_json(json!({"entity_id":id,"status":["needs_action","completed"]}))?
                .body_mut()
                .read_json()?;
            let items = reply["service_response"][id]["items"]
                .as_array()
                .ok_or_else(|| anyhow::anyhow!("Missing items"))?;
            return Ok((
                Value::Array(
                    items
                        .iter()
                        .map(|item| {
                            json!({
                                "uid": item["uid"],
                                "summary": item["summary"],
                                "checked": item["status"] == "completed",
                            })
                        })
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
    fn calendar_returns_sorted_events_for_the_local_day() {
        let day = NaiveDate::from_ymd_opt(2026, 1, 15).unwrap();
        let start = local_day_start(day).unwrap();
        let end = local_day_start(day.succ_opt().unwrap()).unwrap();
        let timed = |summary, start: DateTime<Local>, end: DateTime<Local>| {
            json!({"summary":summary,"start":{"dateTime":start.to_rfc3339()},
                   "end":{"dateTime":end.to_rfc3339()}})
        };
        let hour = TimeDelta::hours(1);
        let reply = [
            timed("Later", start + hour * 3, start + hour * 4),
            timed("Tomorrow", end, end + hour),
            timed("Previous night", start - hour, start + hour),
            timed("Earlier", start + hour, start + hour * 2),
            json!({"summary":"All day","start":{"date":"2026-01-14"},"end":{"date":"2026-01-16"}}),
            json!({"summary":"Ended at midnight","start":{"date":"2026-01-14"},"end":{"date":"2026-01-15"}}),
            json!({"summary":"Invalid","start":{"dateTime":"oops"}}),
        ];
        let events = calendar_events(&reply, start, end);
        assert_eq!(
            events.iter().map(|event| event.summary).collect::<Vec<_>>(),
            ["All day", "Earlier", "Later"]
        );
        assert!(events[0].all_day);
        assert!(!events[1].all_day);
        assert_eq!(events[1].start_at, (start + hour).timestamp());
    }

    #[test]
    fn shared_interval_follows_active_watches() {
        let entry = Entry::default();
        let mut music = Watch::new(entry.clone());
        let mut clock = Watch::new(entry.clone());
        let shortest = || entry.lock().unwrap().intervals.values().copied().min();
        music.read(Duration::from_secs(30));
        clock.read(Duration::from_secs(5));
        assert_eq!(shortest(), Some(Duration::from_secs(5)));
        clock.read(Duration::from_millis(250));
        assert_eq!(shortest(), Some(Duration::from_millis(250)));
        drop(clock);
        assert_eq!(shortest(), Some(Duration::from_secs(30)));
        drop(music);
        assert_eq!(shortest(), None);
    }

    #[test]
    fn a_failed_refresh_invalidates_the_previous_snapshot() {
        let entry = Entry::default();
        let mut requests = Requests::default();
        requests.watched.insert(
            Source::Entity("todo.shopping".into()),
            Watch::new(entry.clone()),
        );
        publish(&entry, Some(json!([])));
        assert!(requests.changed());
        assert_eq!(
            requests
                .get("home_assistant", "todo.shopping", Duration::from_secs(5))
                .as_deref(),
            Some(&json!([]))
        );
        publish(&entry, Some(json!([])));
        assert!(!requests.changed());
        publish(&entry, None);
        assert!(requests.changed());
        assert!(requests
            .get("home_assistant", "todo.shopping", Duration::from_secs(5))
            .is_none());
    }
}
