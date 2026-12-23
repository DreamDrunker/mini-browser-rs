use std::sync::Arc;

use winit::event_loop::EventLoop;

use crate::{
    browser::{BrowserApp, TabToUi, parse_user_url},
    net::spawn_network_thread,
    renderer::FontEngine,
};

mod browser;
mod css;
mod dom;
mod js;
mod layout;
mod net;
mod paint;
mod renderer;
mod scheduler;

const DEFAULT_URL: &str = "about:blank";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let raw_url = std::env::args()
        .nth(1)
        .unwrap_or_else(|| DEFAULT_URL.to_string());
    let initial_url = parse_user_url(&raw_url)?;

    let net_tx = spawn_network_thread();
    let fonts = Arc::new(FontEngine::load_system()?);

    let event_loop = EventLoop::<TabToUi>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    let mut app = BrowserApp::new(initial_url, net_tx, fonts, proxy);
    event_loop.run_app(&mut app)?;
    Ok(())
}
