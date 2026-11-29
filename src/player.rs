use crate::{face::Face, platform::Platform};
use anyhow::{ensure, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::{
    sync::{
        mpsc::{self, Sender},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
type Reply = Sender<Result<()>>;
pub struct Player {
    pub view: Arc<Mutex<Value>>,
    tx: Sender<(Value, Reply)>,
}
impl Player {
    pub fn action(&self, v: Value) -> Result<()> {
        let (tx, rx) = mpsc::channel();
        self.tx
            .send((v, tx))
            .map_err(|_| anyhow::anyhow!("Player stopped"))?;
        rx.recv()?
    }
    pub fn new(
        instance: String,
        platform: Option<Arc<dyn Platform>>,
        index: usize,
        size: (u32, u32),
    ) -> Self {
        let view = Arc::new(Mutex::new(
            json!({"size":size,"on":true,"brightness":65,"face":"","inputs":{},"controls":[],"frame":"","status":"Ready"}),
        ));
        let state = view.clone();
        let (tx, rx) = mpsc::channel::<(Value, Reply)>();
        thread::spawn(move || {
            let mut face = None::<Face>;
            let mut pending = None;
            let mut sending = None::<(mpsc::Receiver<(Vec<u8>, Result<()>)>, bool)>;
            let mut retry = None;
            let mut on = true;
            let mut level = 65;
            let mut ready = platform.is_none();
            let mut heartbeat = Instant::now();
            let mut due = Instant::now();
            let mut present_at = due;
            let mut forced = false;
            loop {
                let message = rx.recv_timeout(Duration::from_millis(8));
                if matches!(message, Err(mpsc::RecvTimeoutError::Disconnected)) {
                    break;
                }
                if let Ok((v, reply)) = message {
                    let result = (|| -> Result<()> {
                        match v["op"].as_str() {
                            Some("face") => {
                                let name = v["face"].as_str().unwrap_or("");
                                let f = Face::open(name, size, Some(&instance))?;
                                let mut s = state.lock().unwrap();
                                s["face"] = json!(name);
                                s["controls"] = f.controls.clone();
                                s["inputs"] = f.inputs.clone();
                                s["frame"] = json!("");
                                forced = f.fps > 0.;
                                face = Some(f);
                                pending = None;
                                retry = None;
                                if let Some((_, current)) = &mut sending {
                                    *current = false;
                                }
                                due = Instant::now();
                            }
                            Some("clear_face") => {
                                face = None;
                                forced = false;
                                retry = None;
                                if let Some((_, current)) = &mut sending {
                                    *current = false;
                                }
                                pending = platform
                                    .as_ref()
                                    .map(|_| vec![0; size.0 as usize * size.1 as usize * 3]);
                                present_at = Instant::now();
                                let mut s = state.lock().unwrap();
                                s["face"] = json!("");
                                s["controls"] = json!([]);
                                s["inputs"] = json!({});
                                s["frame"] = json!("");
                            }
                            Some("input") => {
                                let f = face
                                    .as_mut()
                                    .ok_or_else(|| anyhow::anyhow!("Select a clockface"))?;
                                pending = None;
                                f.input(v["id"].as_str().unwrap_or(""), &v["value"])?;
                                state.lock().unwrap()["inputs"] = f.inputs.clone();
                                forced = f.fps > 0.;
                                due = Instant::now();
                            }
                            Some("power") => {
                                let next = v["value"]
                                    .as_bool()
                                    .ok_or_else(|| anyhow::anyhow!("Expected power state"))?;
                                if let Some(p) = &platform {
                                    p.power(index, next)?;
                                }
                                on = next;
                                if face.is_some() {
                                    pending = None;
                                }
                                state.lock().unwrap()["on"] = json!(on);
                            }
                            Some("brightness") => {
                                let n = v["value"].as_u64().unwrap_or(101);
                                ensure!(n <= 100, "Brightness must be 0–100");
                                if let Some(p) = &platform {
                                    p.brightness(index, n as u8)?;
                                }
                                level = n as u8;
                                state.lock().unwrap()["brightness"] = json!(n);
                            }
                            _ => anyhow::bail!("Unknown action"),
                        }
                        Ok(())
                    })();
                    let _ = reply.send(result);
                }
                if let Some((ack, current)) = &sending {
                    match ack.try_recv() {
                        Ok((_, Ok(()))) => {
                            sending = None;
                            state.lock().unwrap()["status"] = json!("Connected");
                        }
                        Ok((frame, Err(e))) => {
                            if *current {
                                retry = Some(frame);
                            }
                            ready = false;
                            heartbeat = Instant::now() + Duration::from_secs(2);
                            state.lock().unwrap()["status"] = json!(e.to_string());
                            sending = None;
                        }
                        _ => {}
                    }
                }
                if sending.is_none() && Instant::now() >= heartbeat {
                    if let Some(p) = &platform {
                        let result = if ready {
                            p.heartbeat()
                        } else {
                            p.initialize()
                                .and_then(|_| p.brightness(index, level))
                                .and_then(|_| p.power(index, on))
                        };
                        ready = result.is_ok();
                        state.lock().unwrap()["status"] = json!(result
                            .err()
                            .map(|e| e.to_string())
                            .unwrap_or("Connected".into()));
                    }
                    heartbeat = Instant::now() + Duration::from_secs(if ready { 15 } else { 3 });
                }
                if !on || !ready {
                    continue;
                }
                let now = Instant::now();
                if let Some(f) = &mut face {
                    if f.data.borrow_mut().changed() {
                        forced = true;
                        pending = None;
                    }
                    let next = if forced {
                        Some(now)
                    } else {
                        [f.request.get(), (f.fps > 0.).then_some(due)]
                            .into_iter()
                            .flatten()
                            .min()
                    };
                    if let Some(target) = next.filter(|t| {
                        pending.is_none()
                            && (*t <= now + Duration::from_millis(16) || sending.is_some())
                    }) {
                        forced = false;
                        present_at = target.max(now);
                        if f.request.get().is_some_and(|t| t <= present_at) {
                            f.request.set(None);
                        }
                        match f.draw_at(present_at - now) {
                            Ok(frame) => pending = Some(frame),
                            Err(e) => {
                                state.lock().unwrap()["status"] = json!(e.to_string());
                                face = None;
                                continue;
                            }
                        }
                        due = present_at + Duration::from_secs_f64(1. / f.fps.clamp(0.001, 120.));
                    }
                }
                if sending.is_none() && (retry.is_some() || now >= present_at) {
                    if let Some(frame) = retry.take().or_else(|| pending.take()) {
                        state.lock().unwrap()["frame"] = json!(STANDARD.encode(&frame));
                        if let Some(p) = platform.clone() {
                            let (tx, rx) = mpsc::channel();
                            sending = Some((rx, true));
                            thread::spawn(move || {
                                let result = p.frame(index, &frame);
                                let _ = tx.send((frame, result));
                            });
                        }
                    }
                }
            }
        });
        Self { view, tx }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct SlowDisplay {
        frames: Sender<Vec<u8>>,
        ack: Mutex<mpsc::Receiver<()>>,
    }
    impl Platform for SlowDisplay {
        fn displays(&self) -> Vec<(u32, u32)> {
            vec![(64, 64)]
        }
        fn initialize(&self) -> Result<()> {
            Ok(())
        }
        fn power(&self, _: usize, _: bool) -> Result<()> {
            Ok(())
        }
        fn brightness(&self, _: usize, _: u8) -> Result<()> {
            Ok(())
        }
        fn heartbeat(&self) -> Result<()> {
            Ok(())
        }
        fn frame(&self, _: usize, rgb: &[u8]) -> Result<()> {
            self.frames.send(rgb.to_vec())?;
            self.ack.lock().unwrap().recv()?;
            Ok(())
        }
    }
    #[test]
    fn changing_input_discards_buffered_frame_while_waiting_for_ack() -> Result<()> {
        let (frames, received) = mpsc::channel();
        let (ack, gate) = mpsc::channel();
        let key = format!("test-{}", std::process::id());
        let player = Player::new(
            key.clone(),
            Some(Arc::new(SlowDisplay {
                frames,
                ack: Mutex::new(gate),
            })),
            0,
            (64, 64),
        );
        player.action(json!({"op":"face","face":"Orbit.zip"}))?;
        received.recv_timeout(Duration::from_secs(2))?;
        assert!(received.recv_timeout(Duration::from_millis(1150)).is_err());
        player.action(json!({"op":"input","id":"accent","value":"Amber"}))?;
        assert!(received.recv_timeout(Duration::from_millis(50)).is_err());
        ack.send(())?;
        let fresh = received.recv_timeout(Duration::from_secs(1))?;
        assert!(fresh.as_chunks::<3>().0.contains(&[255, 190, 112]));
        drop(player);
        ack.send(())?;
        std::fs::remove_dir_all(std::path::Path::new("state").join(key))?;
        Ok(())
    }
}
