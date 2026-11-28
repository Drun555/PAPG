use crate::platform::Platform;
use anyhow::{ensure, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::{
    net::{IpAddr, SocketAddr},
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};
pub struct Pixoo {
    url: String,
    id: AtomicU32,
    client: ureq::Agent,
}
impl Pixoo {
    pub fn new(ip: IpAddr) -> Self {
        Self {
            url: format!("http://{}/post", SocketAddr::new(ip, 80)),
            id: AtomicU32::new(1),
            client: ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(4)))
                .proxy(None)
                .max_redirects(0)
                .build()
                .into(),
        }
    }
    fn command(&self, p: Value) -> Result<()> {
        let reply: Value = self
            .client
            .post(&self.url)
            .send_json(p)?
            .body_mut()
            .read_json()?;
        ensure!(reply["error_code"] == 0, "Pixoo rejected command: {reply}");
        Ok(())
    }
}
impl Platform for Pixoo {
    fn displays(&self) -> Vec<(u32, u32)> {
        vec![(64, 64)]
    }
    fn initialize(&self) -> Result<()> {
        self.command(json!({"Command":"Channel/SetIndex","SelectIndex":3}))?;
        self.command(json!({"Command":"Draw/ResetHttpGifId"}))?;
        self.id.store(1, Ordering::Relaxed);
        Ok(())
    }
    fn power(&self, _: usize, on: bool) -> Result<()> {
        self.command(json!({"Command":"Channel/OnOffScreen","OnOff":u8::from(on)}))
    }
    fn brightness(&self, _: usize, level: u8) -> Result<()> {
        self.command(json!({"Command":"Channel/SetBrightness","Brightness":level}))
    }
    fn frame(&self, _: usize, rgb: &[u8]) -> Result<()> {
        ensure!(rgb.len() == 64 * 64 * 3, "Invalid frame size");
        let id = self.id.load(Ordering::Relaxed);
        if id > 100 {
            self.initialize()?;
        }
        let id = self.id.load(Ordering::Relaxed);
        self.command(json!({"Command":"Draw/SendHttpGif","PicNum":1,"PicWidth":64,"PicOffset":0,"PicID":id,"PicSpeed":100,"PicData":STANDARD.encode(rgb)}))?;
        self.id.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
    fn heartbeat(&self) -> Result<()> {
        self.command(json!({"Command":"Channel/GetIndex"}))
    }
}
