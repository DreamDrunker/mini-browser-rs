use std::{num::NonZeroU32, sync::Arc, sync::mpsc};

use softbuffer::{Context, Surface};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{ElementState, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, EventLoop},
    keyboard::{Key, NamedKey},
    window::{Window, WindowId},
};

use crate::{
    css::{StyledTree, Stylesheet},
    dom::DomTree,
    layout::LayoutTree,
    net::{HttpMethod, NetRequest, Url, spawn_network_thread},
    paint::DisplayTree,
    renderer::{FontEngine, SoftwareCanvas},
};

mod browser;
mod css;
mod dom;
mod layout;
mod net;
mod paint;
mod renderer;

const INITIAL_WIDTH: f64 = 800.0;
const INITIAL_HEIGHT: f64 = 600.0;
const LINE_SCROLL_STEP: f32 = 40.0;

const DEFAULT_DEMO_HTML: &str = "data:text/html,\
    <style>\
        body { padding: 20px; background-color: #fafafa; }\
        h1 { color: #111; }\
        .card { background-color: #fff3b0; padding: 14px; margin-bottom: 16px; }\
        .note { background-color: #e0f2fe; padding: 12px; margin-bottom: 12px; }\
        a { color: #0066cc; }\
    </style>\
    <div class=\"card\">\
        <h1>Mini Browser RS</h1>\
        <p>纯 Rust 渲染引擎已点亮桌面窗口（fontdb + fontdue + tiny-skia + softbuffer + winit）。</p>\
        <p>支持中文混排、粗体与斜体：<b>Bold 粗体</b> / <i>Italic 斜体</i> / <a href=\"https://example.com\">示例链接</a></p>\
    </div>\
    <div class=\"note\"><p>尝试运行：cargo run -- https://example.com</p></div>\
    <div class=\"note\"><p>尝试拖动窗口缩放观察自动重排，或使用触控板 / 滚轮 / 方向键上下滚屏。</p></div>";

struct BrowserWindow {
    title: String,
    dom: DomTree,
    styled: StyledTree,
    fonts: FontEngine,
    display_tree: DisplayTree,
    content_height: f32,
    scroll_y: f32,
    window: Option<Arc<Window>>,
    surface: Option<Surface<Arc<Window>, Arc<Window>>>,
}

impl BrowserWindow {
    fn new(title: String, dom: DomTree, styled: StyledTree, fonts: FontEngine) -> Self {
        Self {
            title,
            dom,
            styled,
            fonts,
            display_tree: DisplayTree::default(),
            content_height: 0.0,
            scroll_y: 0.0,
            window: None,
            surface: None,
        }
    }

    fn relayout(&mut self) {
        let Some(window) = &self.window else {
            return;
        };
        let scale = window.scale_factor() as f32;
        let size = window.inner_size();
        let viewport_w = (size.width as f32 / scale).max(1.0);
        let viewport_h = (size.height as f32 / scale).max(1.0);

        let layout = LayoutTree::build(&self.dom, &self.styled, &self.fonts, viewport_w);
        self.content_height = layout
            .root()
            .map_or(0.0, |root| layout.get(root).padding_rect.bottom());
        self.display_tree = DisplayTree::build(&self.dom, &layout, &self.styled);
        self.clamp_scroll(viewport_h);
    }

    fn clamp_scroll(&mut self, viewport_h: f32) {
        let max_scroll = (self.content_height - viewport_h).max(0.0);
        self.scroll_y = self.scroll_y.clamp(0.0, max_scroll);
    }

    fn scroll_by(&mut self, delta_y: f32) {
        let Some(window) = self.window.clone() else {
            return;
        };
        let scale = window.scale_factor() as f32;
        let viewport_h = (window.inner_size().height as f32 / scale).max(1.0);
        self.scroll_y += delta_y;
        self.clamp_scroll(viewport_h);
        window.request_redraw();
    }

    fn redraw(&mut self) {
        let (Some(window), Some(surface)) = (&self.window, &mut self.surface) else {
            return;
        };
        let size = window.inner_size();
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            return;
        };
        if surface.resize(w, h).is_err() {
            return;
        }
        let scale = window.scale_factor() as f32;
        let canvas = SoftwareCanvas::render(
            &self.display_tree,
            &self.fonts,
            size.width,
            size.height,
            self.scroll_y,
            scale,
        );
        if let Ok(mut buffer) = surface.buffer_mut() {
            canvas.write_to_argb(&mut buffer);
            let _ = buffer.present();
        }
    }
}

impl ApplicationHandler for BrowserWindow {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title(&self.title)
            .with_inner_size(LogicalSize::new(INITIAL_WIDTH, INITIAL_HEIGHT));
        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .expect("failed to create window"),
        );
        let context = Context::new(window.clone()).expect("failed to create softbuffer context");
        let surface =
            Surface::new(&context, window.clone()).expect("failed to create softbuffer surface");

        self.window = Some(window.clone());
        self.surface = Some(surface);
        self.relayout();
        window.request_redraw();
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                self.relayout();
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let scale = self
                    .window
                    .as_ref()
                    .map_or(1.0, |w| w.scale_factor() as f32);
                let delta_y = match delta {
                    MouseScrollDelta::LineDelta(_, lines) => -lines * LINE_SCROLL_STEP,
                    MouseScrollDelta::PixelDelta(pos) => -(pos.y as f32) / scale,
                };
                self.scroll_by(delta_y);
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                match event.logical_key {
                    Key::Named(NamedKey::Escape) => event_loop.exit(),
                    Key::Named(NamedKey::ArrowDown) => self.scroll_by(LINE_SCROLL_STEP),
                    Key::Named(NamedKey::ArrowUp) => self.scroll_by(-LINE_SCROLL_STEP),
                    Key::Named(NamedKey::PageDown) => self.scroll_by(LINE_SCROLL_STEP * 8.0),
                    Key::Named(NamedKey::PageUp) => self.scroll_by(-LINE_SCROLL_STEP * 8.0),
                    _ => {}
                }
            }
            WindowEvent::RedrawRequested => self.redraw(),
            _ => {}
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let raw_url = std::env::args()
        .nth(1)
        .unwrap_or_else(|| DEFAULT_DEMO_HTML.to_string());
    let url = Url::parse(raw_url.as_str())?;

    let net_tx = spawn_network_thread();
    let (reply_tx, reply_rx) = mpsc::channel();
    net_tx.send(NetRequest {
        top_level_origin: url.origin(),
        url,
        method: HttpMethod::Get,
        reply_to: reply_tx,
    })?;
    let response = reply_rx.recv()??;

    let dom = DomTree::parse(&response.body);
    let sheets = Stylesheet::from_dom(&dom);
    let styled = StyledTree::compute(&dom, &sheets);
    let fonts = FontEngine::load_system()?;

    let title = format!("mini-browser-rs — {}", response.final_url);
    let mut app = BrowserWindow::new(title, dom, styled, fonts);
    let event_loop = EventLoop::new()?;
    event_loop.run_app(&mut app)?;
    Ok(())
}
