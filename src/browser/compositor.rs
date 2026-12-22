use std::collections::HashMap;

use crate::{
    browser::protocol::{TabId, TabToUi},
    net::Url,
    paint::{DisplayTree, LayerId},
};

#[derive(Debug)]
pub struct CommittedFrame {
    pub display_tree: DisplayTree,
    pub content_height: f32,
    pub current_url: Url,
    pub scroll_y: f32,
    pub layer_offsets: HashMap<LayerId, (f32, f32)>,
}

#[derive(Default)]
pub struct Compositor {
    frames: HashMap<TabId, CommittedFrame>,
}

impl Compositor {
    pub fn apply(&mut self, msg: TabToUi, viewport_h: f32) {
        match msg {
            TabToUi::CommitFrame {
                tab_id,
                display_tree,
                content_height,
                current_url,
            } => {
                let prev_scroll = self
                    .frames
                    .get(&tab_id)
                    .filter(|prev| prev.current_url == current_url)
                    .map_or(0.0, |prev| prev.scroll_y);
                let max_scroll = (content_height - viewport_h).max(0.0);
                self.frames.insert(
                    tab_id,
                    CommittedFrame {
                        display_tree,
                        content_height,
                        current_url,
                        scroll_y: prev_scroll.clamp(0.0, max_scroll),
                        layer_offsets: HashMap::new(),
                    },
                );
            }
            TabToUi::UpdateLayer {
                tab_id,
                layer_id,
                translation,
            } => {
                if let Some(frame) = self.frames.get_mut(&tab_id) {
                    frame.layer_offsets.insert(layer_id, translation);
                }
            }
        }
    }
    pub fn scroll(&mut self, tab_id: TabId, delta_y: f32, viewport_h: f32) {
        let Some(frame) = self.frames.get_mut(&tab_id) else {
            return;
        };
        let max_scroll = (frame.content_height - viewport_h).max(0.0);
        frame.scroll_y = (frame.scroll_y + delta_y).clamp(0.0, max_scroll);
    }
    pub fn frame(&self, tab_id: TabId) -> Option<&CommittedFrame> {
        self.frames.get(&tab_id)
    }
}
