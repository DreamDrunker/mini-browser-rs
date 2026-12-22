use crate::{
    net::Url,
    paint::{DisplayTree, LayerId},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TabId(pub usize);

#[derive(Debug)]
pub enum UiToTab {
    LoadUrl(Url),
    Click { x: f32, y: f32 },
    KeyInput(char),
    Backspace,
    Resize { width: f32, height: f32 },
    GoBack,
}

#[derive(Debug)]
pub enum TabToUi {
    CommitFrame {
        tab_id: TabId,
        display_tree: DisplayTree,
        content_height: f32,
        current_url: Url,
    },
    UpdateLayer {
        tab_id: TabId,
        layer_id: LayerId,
        translation: (f32, f32),
    },
}
