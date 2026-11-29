use crate::platform::Platform;
use anyhow::{anyhow, ensure, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::{
    net::{IpAddr, SocketAddr},
    sync::{Mutex, MutexGuard},
    thread,
    time::Duration,
};

const COMMAND_DELAY: Duration = Duration::from_millis(50);
const WAKE_SETTLE_DELAY: Duration = Duration::from_millis(200);

pub struct Pixoo {
    connection: Mutex<Connection>,
}

struct Connection {
    url: String,
    last_pic_id: Option<u64>,
    client: ureq::Agent,
}
impl Pixoo {
    pub fn new(ip: IpAddr) -> Self {
        Self {
            connection: Mutex::new(Connection {
                url: format!("http://{}/post", SocketAddr::new(ip, 80)),
                last_pic_id: None,
                client: ureq::Agent::config_builder()
                    .timeout_global(Some(Duration::from_secs(4)))
                    .proxy(None)
                    .max_redirects(0)
                    .build()
                    .into(),
            }),
        }
    }

    fn connection(&self) -> Result<MutexGuard<'_, Connection>> {
        self.connection
            .lock()
            .map_err(|_| anyhow!("Pixoo connection lock poisoned"))
    }
}

impl Connection {
    fn command(&self, p: Value) -> Result<Value> {
        let mut response = self.client.post(&self.url).send_json(p)?;
        let reply = response.body_mut().read_json::<Value>();
        if response.status() == 200 {
            thread::sleep(COMMAND_DELAY);
        }
        let reply = reply?;
        ensure!(reply["error_code"] == 0, "Pixoo rejected command: {reply}");
        Ok(reply)
    }
}
impl Platform for Pixoo {
    fn displays(&self) -> Vec<(u32, u32)> {
        vec![(64, 64)]
    }
    fn initialize(&self) -> Result<()> {
        let mut connection = self.connection()?;
        connection.last_pic_id = None;
        let reply = connection.command(json!({"Command":"Draw/GetHttpGifId"}))?;
        let id = reply["PicId"]
            .as_u64()
            .ok_or_else(|| anyhow!("Invalid Pixoo PicId: {reply}"))?;
        connection.last_pic_id = Some(id);
        Ok(())
    }
    fn power(&self, _: usize, on: bool) -> Result<()> {
        let connection = self.connection()?;
        connection.command(json!({"Command":"Channel/OnOffScreen","OnOff":u8::from(on)}))?;
        if on {
            thread::sleep(WAKE_SETTLE_DELAY);
            connection.command(json!({"Command":"Channel/SetIndex","SelectIndex":3}))?;
        }
        Ok(())
    }
    fn brightness(&self, _: usize, level: u8) -> Result<()> {
        self.connection()?
            .command(json!({"Command":"Channel/SetBrightness","Brightness":level}))?;
        Ok(())
    }
    fn frame(&self, _: usize, rgb: &[u8]) -> Result<()> {
        ensure!(rgb.len() == 64 * 64 * 3, "Invalid frame size");
        let pic_data = STANDARD.encode(rgb);
        let mut connection = self.connection()?;
        // A lost acknowledgement can mean the display already used this ID.
        // Leave it unsynchronized on error until initialize reads the display again.
        let id = connection
            .last_pic_id
            .take()
            .ok_or_else(|| anyhow!("Pixoo PicId is not synchronized"))?
            .checked_add(1)
            .ok_or_else(|| anyhow!("Pixoo PicId overflow"))?;
        connection.command(json!({
            "Command": "Draw/SendHttpGif",
            "PicNum": 1,
            "PicWidth": 64,
            "PicOffset": 0,
            "PicID": id,
            "PicSpeed": 100,
            "PicData": pic_data,
        }))?;
        connection.last_pic_id = Some(id);
        Ok(())
    }
    fn heartbeat(&self) -> Result<()> {
        self.connection()?
            .command(json!({"Command":"Channel/GetIndex"}))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::Ipv4Addr, time::Instant};
    use tiny_http::{Response, Server};

    #[test]
    fn wake_and_reconnect_preserve_device_picture_sequence() -> Result<()> {
        let server = Server::http((Ipv4Addr::LOCALHOST, 0)).map_err(anyhow::Error::msg)?;
        let pixoo = Pixoo::new(Ipv4Addr::LOCALHOST.into());
        {
            let mut connection = pixoo.connection()?;
            connection.url = format!("http://{}/post", server.server_addr());
        }

        let server = thread::spawn(move || -> Result<_> {
            let mut commands = Vec::new();
            for index in 0..9 {
                let mut request = server
                    .recv_timeout(Duration::from_secs(2))?
                    .ok_or_else(|| anyhow!("Timed out waiting for Pixoo command"))?;
                let body: Value = serde_json::from_reader(request.as_reader())?;
                commands.push((body, Instant::now()));
                let reply = match index {
                    3 => json!({"error_code":0,"PicId":99}),
                    6 => json!({"error_code":1}),
                    7 => json!({"error_code":0,"PicId":150}),
                    _ => json!({"error_code":0}),
                };
                request.respond(Response::from_string(reply.to_string()))?;
            }
            Ok(commands)
        });

        pixoo.power(0, false)?;
        pixoo.power(0, true)?;
        pixoo.initialize()?;
        let frame = [0; 64 * 64 * 3];
        pixoo.frame(0, &frame)?;
        pixoo.frame(0, &frame)?;
        assert!(pixoo.frame(0, &frame).is_err());
        pixoo.initialize()?;
        pixoo.frame(0, &frame)?;
        let completed = Instant::now();
        let commands = server.join().expect("Mock Pixoo server panicked")?;

        assert_eq!(
            commands[0].0,
            json!({"Command":"Channel/OnOffScreen","OnOff":0})
        );
        assert_eq!(
            commands[1].0,
            json!({"Command":"Channel/OnOffScreen","OnOff":1})
        );
        assert_eq!(
            commands[2].0,
            json!({"Command":"Channel/SetIndex","SelectIndex":3})
        );
        assert!(commands[2].1 - commands[1].1 >= COMMAND_DELAY + WAKE_SETTLE_DELAY);
        assert!(commands[3].1 - commands[2].1 >= COMMAND_DELAY);
        let commands = &commands[3..];
        assert_eq!(commands[0].0["Command"], "Draw/GetHttpGifId");
        assert_eq!(commands[4].0["Command"], "Draw/GetHttpGifId");
        for (index, id) in [(1, 100), (2, 101), (3, 102), (5, 151)] {
            let command = &commands[index].0;
            assert_eq!(command["Command"], "Draw/SendHttpGif");
            assert_eq!(command["PicID"], id);
            assert_eq!(command["PicNum"], 1);
            assert_eq!(command["PicOffset"], 0);
        }
        for pair in commands.windows(2) {
            assert!(pair[1].1 - pair[0].1 >= COMMAND_DELAY);
        }
        assert!(completed - commands[5].1 >= COMMAND_DELAY);
        Ok(())
    }
}
