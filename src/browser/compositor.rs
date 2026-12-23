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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_scroll_on_same_url_recommit_and_resets_on_new_url() {
        let mut comp = Compositor::default();
        let tab = TabId(0);
        let url_a = Url::parse("http://a.test/page").unwrap();
        let url_b = Url::parse("http://a.test/other").unwrap();

        comp.apply(
            TabToUi::CommitFrame {
                tab_id: tab,
                display_tree: DisplayTree::default(),
                content_height: 1000.0,
                current_url: url_a.clone(),
            },
            400.0,
        );
        comp.scroll(tab, 250.0, 400.0);
        assert_eq!(comp.frame(tab).unwrap().scroll_y, 250.0);

        // 同 URL 重新提交（例如 resize 或输入框打字重绘）：保留 scroll_y，超界时钳制
        comp.apply(
            TabToUi::CommitFrame {
                tab_id: tab,
                display_tree: DisplayTree::default(),
                content_height: 550.0,
                current_url: url_a,
            },
            400.0,
        );
        assert_eq!(comp.frame(tab).unwrap().scroll_y, 150.0);

        // 跳转到新 URL：scroll_y 重置回顶部 0.0
        comp.apply(
            TabToUi::CommitFrame {
                tab_id: tab,
                display_tree: DisplayTree::default(),
                content_height: 1000.0,
                current_url: url_b,
            },
            400.0,
        );
        assert_eq!(comp.frame(tab).unwrap().scroll_y, 0.0);
    }

    #[test]
    fn updates_transform_layer_offset_in_place_without_replacing_frame() {
        let mut comp = Compositor::default();
        let tab = TabId(1);
        comp.apply(
            TabToUi::CommitFrame {
                tab_id: tab,
                display_tree: DisplayTree::default(),
                content_height: 600.0,
                current_url: Url::parse("http://a.test/").unwrap(),
            },
            300.0,
        );
        comp.apply(
            TabToUi::UpdateLayer {
                tab_id: tab,
                layer_id: LayerId(7),
                translation: (42.0, -10.0),
            },
            300.0,
        );
        assert_eq!(
            comp.frame(tab).unwrap().layer_offsets.get(&LayerId(7)),
            Some(&(42.0, -10.0))
        );
    }
}
