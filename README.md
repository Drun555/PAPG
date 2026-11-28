# Platform Agnostic Pixels Generator

Run `cargo run --release` from this directory and open http://127.0.0.1:8080. The build uses the Rust renderer and Lua runtime from the sibling `../Engine` checkout. Set `PAPG_BIND` to change the listening address. The local control interface has no authentication.

Drop ZIP archives into `clockfaces/`. Each archive must have a root-level `clockface.lua` and may include image assets. The gallery updates while the server is running. Preview runs a virtual 64 × 64 display. To drive hardware, choose **Add device**, enter its LAN IP address, select its platform, and click a clockface. The server keeps drawing after the browser closes.

Devices are saved in `devices.json`. Each display has an independent player. Clockface inputs and Lua store values live under `state/` per device, display, and archive. After restarting PAPG, select the clockface for each physical display again.

Platform implementations live in `platforms/`. Implement the trait and register the platform in `src/platform.rs`. Display dimensions are reported by the driver. The Pixoo 64 driver sends raw RGB frames to the local HTTP API and checks its application-level acknowledgement. Each player can render one frame ahead. Input invalidates that buffered frame. Failed transfers retry the in-flight frame after reconnecting.

The React WebUI uses [Pixelact UI](https://www.pixelactui.com) Button, Input and Select components, with Press Start 2P. Component sources and their license are in `web/vendor/pixelact/`. To rebuild the bundled frontend after editing it, run `npm ci && npm run build` in `web/`, then rebuild the Rust binary.

## Home Assistant

Open **Settings** at the top of the sidebar to save the Home Assistant URL and long-lived access token. PAPG applies changes immediately and stores them in `home-assistant.json` beside `devices.json`. Select the face and expand **Settings** to enter entity IDs declared by its author. See the [Lua data contract](../HOME_ASSISTANT.md) for the returned values and an example.
