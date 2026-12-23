use crate::{
    css::{Color, FontStyle, FontWeight},
    layout::Rect,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LayerId(pub usize);

#[derive(Clone, Debug, PartialEq)]
pub enum DisplayCommand {
    Rect {
        rect: Rect,
        color: Color,
    },
    Text {
        x: f32,
        y: f32,
        text: String,
        font_size: f32,
        weight: FontWeight,
        style: FontStyle,
        color: Color,
    },
    Line {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        color: Color,
        thickness: f32,
    },
    Outline {
        rect: Rect,
        color: Color,
        thickness: f32,
    },
    TransformLayer {
        id: LayerId,
        tx: f32,
        ty: f32,
        children: Vec<DisplayCommand>,
    },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DisplayTree {
    pub(super) commands: Vec<DisplayCommand>,
}

impl DisplayTree {
    pub fn from_commands(commands: Vec<DisplayCommand>) -> Self {
        Self { commands }
    }
    pub fn commands(&self) -> &[DisplayCommand] {
        &self.commands
    }
    pub fn is_empty(&self) -> bool {
        self.commands().is_empty()
    }
}
