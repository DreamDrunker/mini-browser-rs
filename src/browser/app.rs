use std::{
    collections::HashMap,
    num::NonZeroU32,
    sync::{Arc, mpsc},
};

use softbuffer::{Context, Surface};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, EventLoopProxy},
    keyboard::{Key, ModifiersState, NamedKey},
    window::{Window, WindowId},
};

use crate::{
    browser::{
        chrome::{CHROME_HEIGHT, Chrome, ChromeAction},
        compositor::Compositor,
        doc_host::TabSender,
        protocol::{TabId, TabToUi, UiToTab},
        tab::spawn_tab_thread,
    },
    net::{NetRequest, Url, UrlError},
    renderer::{FontEngine, SoftwareCanvas},
};

const INITIAL_WIDTH: f64 = 900.0;
const INITIAL_HEIGHT: f64 = 660.0;
const LINE_SCROLL_STEP: f32 = 40.0;

/// 浏览器 UI / 合成主线程应用，驱动 `winit` 事件循环并协调多 Tab 线程与常驻网络线程。
pub struct BrowserApp {
    net_tx: mpsc::Sender<NetRequest>,
    fonts: Arc<FontEngine>,
    proxy: EventLoopProxy<TabToUi>,
    tabs: Vec<(TabId, TabSender)>,
    active_tab: TabId,
    next_tab_id: usize,
    compositor: Compositor,
    chrome: Chrome,
    cursor_pos: (f32, f32),
    modifiers: ModifiersState,
    window: Option<Arc<Window>>,
    surface: Option<Surface<Arc<Window>, Arc<Window>>>,
}

impl BrowserApp {
    pub fn new(
        initial_url: Url,
        net_tx: mpsc::Sender<NetRequest>,
        fonts: Arc<FontEngine>,
        proxy: EventLoopProxy<TabToUi>,
    ) -> Self {
        let mut app = Self {
            net_tx,
            fonts,
            proxy,
            tabs: Vec::new(),
            active_tab: TabId(0),
            next_tab_id: 0,
            compositor: Compositor::default(),
            chrome: Chrome::default(),
            cursor_pos: (0.0, 0.0),
            modifiers: ModifiersState::empty(),
            window: None,
            surface: None,
        };
        app.open_tab(initial_url);
        app
    }

    fn logical_viewport(&self) -> (f32, f32) {
        let Some(window) = &self.window else {
            return (INITIAL_WIDTH as f32, INITIAL_HEIGHT as f32);
        };
        let scale = window.scale_factor() as f32;
        let size = window.inner_size();
        (
            (size.width as f32 / scale).max(1.0),
            (size.height as f32 / scale).max(1.0),
        )
    }

    fn content_viewport_height(&self) -> f32 {
        (self.logical_viewport().1 - CHROME_HEIGHT).max(1.0)
    }

    fn open_tab(&mut self, initial_url: Url) {
        let tab_id = TabId(self.next_tab_id);
        self.next_tab_id += 1;

        let (viewport_w, _) = self.logical_viewport();
        let proxy = self.proxy.clone();
        let tx = spawn_tab_thread(
            tab_id,
            viewport_w,
            self.net_tx.clone(),
            self.fonts.clone(),
            move |msg| {
                let _ = proxy.send_event(msg);
            },
        );
        let _ = tx.send(UiToTab::LoadUrl(initial_url));
        self.tabs.push((tab_id, tx));
        self.active_tab = tab_id;
        self.chrome.blur();
        self.request_redraw();
    }

    fn send_to_active(&self, msg: UiToTab) {
        if let Some((_, tx)) = self.tabs.iter().find(|(id, _)| *id == self.active_tab) {
            let _ = tx.send(msg);
        }
    }

    fn active_url_string(&self) -> String {
        self.compositor
            .frame(self.active_tab)
            .map(|frame| frame.current_url.to_string())
            .unwrap_or_default()
    }

    fn tab_label(&self, tab_id: TabId) -> String {
        let Some(frame) = self.compositor.frame(tab_id) else {
            return format!("Tab {}", tab_id.0 + 1);
        };
        match &frame.current_url {
            Url::Http { host, .. } => host.clone(),
            Url::File(path) => path
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or("file")
                .to_string(),
            Url::Data { .. } => "data:".to_string(),
            Url::About(page) => format!("about:{page}"),
        }
    }

    fn request_redraw(&self) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    fn sync_window_title(&self) {
        if let Some(window) = &self.window {
            let title = match self.compositor.frame(self.active_tab) {
                Some(frame) => format!("mini-browser-rs — {}", frame.current_url),
                None => "mini-browser-rs".to_string(),
            };
            window.set_title(&title);
        }
    }

    fn handle_chrome_action(&mut self, action: ChromeAction) {
        match action {
            ChromeAction::NewTab => self.open_tab(Url::About("blank".into())),
            ChromeAction::SelectTab(tab_id) => {
                self.active_tab = tab_id;
                self.sync_window_title();
                self.request_redraw();
            }
            ChromeAction::GoBack => self.send_to_active(UiToTab::GoBack),
            ChromeAction::Navigate(raw) => {
                if let Ok(url) = parse_user_url(&raw) {
                    self.send_to_active(UiToTab::LoadUrl(url));
                }
            }
            ChromeAction::None => {}
        }
    }

    fn handle_left_click(&mut self) {
        let (x, y) = self.cursor_pos;
        if y < CHROME_HEIGHT {
            let (viewport_w, _) = self.logical_viewport();
            let labels: Vec<(TabId, String)> = self
                .tabs
                .iter()
                .map(|&(id, _)| (id, self.tab_label(id)))
                .collect();
            let tab_refs: Vec<(TabId, &str)> = labels
                .iter()
                .map(|(id, label)| (*id, label.as_str()))
                .collect();
            let active_url = self.active_url_string();
            let action = self
                .chrome
                .handle_click(x, y, viewport_w, &tab_refs, &active_url);
            self.handle_chrome_action(action);
            self.request_redraw();
            return;
        }

        let was_focused = self.chrome.is_address_focused();
        self.chrome.blur();
        let scroll_y = self
            .compositor
            .frame(self.active_tab)
            .map_or(0.0, |frame| frame.scroll_y);
        self.send_to_active(UiToTab::Click {
            x,
            y: y - CHROME_HEIGHT + scroll_y,
        });
        if was_focused {
            self.request_redraw();
        }
    }

    fn scroll_active(&mut self, delta_y: f32) {
        let content_h = self.content_viewport_height();
        self.compositor.scroll(self.active_tab, delta_y, content_h);
        self.request_redraw();
    }

    fn redraw(&mut self) {
        let Some(window) = self.window.clone() else {
            return;
        };
        let size = window.inner_size();
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            return;
        };

        let scale = window.scale_factor() as f32;
        let viewport_w = (size.width as f32 / scale).max(1.0);
        let labels: Vec<(TabId, String)> = self
            .tabs
            .iter()
            .map(|&(id, _)| (id, self.tab_label(id)))
            .collect();
        let tab_refs: Vec<(TabId, &str)> = labels
            .iter()
            .map(|(id, label)| (*id, label.as_str()))
            .collect();
        let active_url = self.active_url_string();
        let chrome_tree = self
            .chrome
            .paint(viewport_w, &tab_refs, self.active_tab, &active_url);

        let mut canvas = SoftwareCanvas::new(size.width, size.height);
        if let Some(frame) = self.compositor.frame(self.active_tab) {
            canvas.paint(
                &frame.display_tree,
                &self.fonts,
                &frame.layer_offsets,
                CHROME_HEIGHT - frame.scroll_y,
                scale,
            );
        }
        canvas.paint(&chrome_tree, &self.fonts, &HashMap::new(), 0.0, scale);

        let Some(surface) = self.surface.as_mut() else {
            return;
        };
        if surface.resize(w, h).is_err() {
            return;
        }
        if let Ok(mut buffer) = surface.buffer_mut() {
            canvas.write_to_argb(&mut buffer);
            let _ = buffer.present();
        }
    }
}

impl ApplicationHandler<TabToUi> for BrowserApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("mini-browser-rs")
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

        let (viewport_w, _) = self.logical_viewport();
        let content_h = self.content_viewport_height();
        for (_, tx) in &self.tabs {
            let _ = tx.send(UiToTab::Resize {
                width: viewport_w,
                height: content_h,
            });
        }
        self.sync_window_title();
        window.request_redraw();
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: TabToUi) {
        let content_h = self.content_viewport_height();
        self.compositor.apply(event, content_h);
        self.sync_window_title();
        self.request_redraw();
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::ModifiersChanged(mods) => self.modifiers = mods.state(),
            WindowEvent::CursorMoved { position, .. } => {
                let scale = self
                    .window
                    .as_ref()
                    .map_or(1.0, |w| w.scale_factor() as f32);
                self.cursor_pos = (position.x as f32 / scale, position.y as f32 / scale);
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => self.handle_left_click(),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                let (viewport_w, _) = self.logical_viewport();
                let content_h = self.content_viewport_height();
                for (_, tx) in &self.tabs {
                    let _ = tx.send(UiToTab::Resize {
                        width: viewport_w,
                        height: content_h,
                    });
                }
                self.compositor.scroll(self.active_tab, 0.0, content_h);
                self.request_redraw();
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
                self.scroll_active(delta_y);
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                if self.modifiers.super_key() || self.modifiers.control_key() {
                    return;
                }
                match event.logical_key {
                    Key::Named(NamedKey::Escape) => {
                        if self.chrome.is_address_focused() {
                            self.chrome.blur();
                            self.request_redraw();
                        } else {
                            event_loop.exit();
                        }
                    }
                    Key::Named(NamedKey::Enter) => {
                        let action = self.chrome.handle_enter();
                        self.handle_chrome_action(action);
                        self.request_redraw();
                    }
                    Key::Named(NamedKey::Backspace) => {
                        if self.chrome.is_address_focused() {
                            if self.chrome.handle_backspace() {
                                self.request_redraw();
                            }
                        } else {
                            self.send_to_active(UiToTab::Backspace);
                        }
                    }
                    Key::Named(NamedKey::ArrowDown) if !self.chrome.is_address_focused() => {
                        self.scroll_active(LINE_SCROLL_STEP);
                    }
                    Key::Named(NamedKey::ArrowUp) if !self.chrome.is_address_focused() => {
                        self.scroll_active(-LINE_SCROLL_STEP);
                    }
                    Key::Named(NamedKey::PageDown) if !self.chrome.is_address_focused() => {
                        self.scroll_active(LINE_SCROLL_STEP * 8.0);
                    }
                    Key::Named(NamedKey::PageUp) if !self.chrome.is_address_focused() => {
                        self.scroll_active(-LINE_SCROLL_STEP * 8.0);
                    }
                    _ => {
                        if let Some(text) = &event.text {
                            if self.chrome.is_address_focused() {
                                let mut changed = false;
                                for ch in text.chars() {
                                    changed |= self.chrome.handle_key_input(ch);
                                }
                                if changed {
                                    self.request_redraw();
                                }
                            } else {
                                for ch in text.chars() {
                                    self.send_to_active(UiToTab::KeyInput(ch));
                                }
                            }
                        }
                    }
                }
            }
            WindowEvent::RedrawRequested => self.redraw(),
            _ => {}
        }
    }
}

/// 解析用户在 CLI 或地址栏输入的网址；未带协议前缀时默认补齐 `http://`。
pub fn parse_user_url(raw: &str) -> Result<Url, UrlError> {
    let trimmed = raw.trim();
    if trimmed.contains("://")
        || trimmed.starts_with("data:")
        || trimmed.starts_with("about:")
        || trimmed.starts_with("file:")
    {
        Url::parse(trimmed)
    } else {
        Url::parse(&format!("http://{trimmed}"))
    }
}
