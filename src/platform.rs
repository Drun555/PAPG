use anyhow::Result;
use std::net::IpAddr;
#[path = "../platforms/pixoo64.rs"]
mod pixoo64;
pub trait Platform: Send + Sync {
    fn displays(&self) -> Vec<(u32, u32)>;
    fn initialize(&self) -> Result<()>;
    fn power(&self, display: usize, on: bool) -> Result<()>;
    fn brightness(&self, display: usize, level: u8) -> Result<()>;
    fn frame(&self, display: usize, rgb: &[u8]) -> Result<()>;
    fn heartbeat(&self) -> Result<()>;
}
pub const PLATFORMS: &[&str] = &["Pixoo 64"];
pub fn connect(name: &str, ip: IpAddr) -> Result<Box<dyn Platform>> {
    match name {
        "Pixoo 64" => Ok(Box::new(pixoo64::Pixoo::new(ip))),
        _ => anyhow::bail!("Unknown platform"),
    }
}
