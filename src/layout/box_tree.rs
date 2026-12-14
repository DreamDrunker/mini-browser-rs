use crate::{css::Edges, dom::NodeId};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LayoutId(pub usize);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub const ZERO: Self = Self {
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
    };
    pub fn right(self) -> f32 {
        self.x + self.width
    }
    pub fn bottom(self) -> f32 {
        self.y + self.height
    }
    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    pub fn expand(self, edges: Edges) -> Self {
        Self {
            x: self.x - edges.left,
            y: self.y - edges.top,
            width: self.width + edges.left + edges.right,
            height: self.height + edges.top + edges.bottom,
        }
    }
    pub fn translate(self, dx: f32, dy: f32) -> Self {
        Self {
            x: self.x + dx,
            y: self.y + dy,
            width: self.width,
            height: self.height,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum LayoutKind {
    Block,
    AnonymousBlock,
    Flex,
    Line,
    TextRun(String),
    InlineBlock,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LayoutBox {
    pub id: LayoutId,
    pub node: Option<NodeId>,
    pub kind: LayoutKind,
    pub content_rect: Rect,
    pub padding_rect: Rect,
    pub parent: Option<LayoutId>,
    pub children: Vec<LayoutId>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayoutTree {
    boxes: Vec<LayoutBox>,
    root: Option<LayoutId>,
}

impl LayoutTree {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn root(&self) -> Option<LayoutId> {
        self.root
    }
    pub fn get(&self, id: LayoutId) -> &LayoutBox {
        &self.boxes[id.0]
    }
    pub fn len(&self) -> usize {
        self.boxes.len()
    }
    pub fn is_empty(&self) -> bool {
        self.boxes.is_empty()
    }
    pub(super) fn push_box(
        &mut self,
        node: Option<NodeId>,
        kind: LayoutKind,
        content_rect: Rect,
        padding_rect: Rect,
        parent: Option<LayoutId>,
    ) -> LayoutId {
        let id = LayoutId(self.boxes.len());
        self.boxes.push(LayoutBox {
            id,
            node,
            kind,
            content_rect,
            padding_rect,
            parent,
            children: Vec::new(),
        });
        match parent {
            Some(parent_id) => self.boxes[parent_id.0].children.push(id),
            None if self.root.is_none() => self.root = Some(id),
            None => {}
        }
        id
    }
    pub(super) fn set_rects(&mut self, id: LayoutId, content_rect: Rect, padding_rect: Rect) {
        let b = &mut self.boxes[id.0];
        b.content_rect = content_rect;
        b.padding_rect = padding_rect;
    }
    pub fn preorder(&self) -> Vec<LayoutId> {
        let Some(root_id) = self.root else {
            return Vec::new();
        };
        let mut result = Vec::with_capacity(self.boxes.len());
        let mut stack = vec![root_id];
        while let Some(id) = stack.pop() {
            result.push(id);
            for &child in self.boxes[id.0].children.iter().rev() {
                stack.push(child)
            }
        }
        result
    }
    pub fn hit_test(&self, x: f32, y: f32) -> Option<NodeId> {
        self.preorder().into_iter().rev().find_map(|id| {
            let b = &self.boxes[id.0];
            match b.padding_rect.contains(x, y) {
                true => b.node,
                false => None,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_geometry_expand_translate_and_half_open_contains() {
        let r = Rect {
            x: 10.0,
            y: 20.0,
            width: 100.0,
            height: 40.0,
        };
        assert_eq!(r.right(), 110.0);
        assert_eq!(r.bottom(), 60.0);
        assert!(r.contains(10.0, 20.0));
        assert!(r.contains(109.9, 59.9));
        assert!(!r.contains(110.0, 20.0));
        assert!(!r.contains(10.0, 60.0));

        let expanded = r.expand(Edges {
            top: 4.0,
            right: 6.0,
            bottom: 8.0,
            left: 2.0,
        });
        assert_eq!(
            expanded,
            Rect {
                x: 8.0,
                y: 16.0,
                width: 108.0,
                height: 52.0,
            }
        );

        assert_eq!(
            r.translate(5.0, -10.0),
            Rect {
                x: 15.0,
                y: 10.0,
                width: 100.0,
                height: 40.0,
            }
        );
    }

    #[test]
    fn builds_arena_updates_rects_and_traverses_preorder() {
        let mut tree = LayoutTree::new();
        assert!(tree.is_empty());
        assert_eq!(tree.root(), None);
        assert!(tree.preorder().is_empty());

        let root = tree.push_box(Some(NodeId(0)), LayoutKind::Block, Rect::ZERO, Rect::ZERO, None);
        let child1 = tree.push_box(
            Some(NodeId(1)),
            LayoutKind::Block,
            Rect::ZERO,
            Rect::ZERO,
            Some(root),
        );
        let child2 = tree.push_box(
            Some(NodeId(2)),
            LayoutKind::Block,
            Rect::ZERO,
            Rect::ZERO,
            Some(root),
        );
        let final_rect = Rect {
            x: 0.0,
            y: 0.0,
            width: 800.0,
            height: 120.0,
        };
        tree.set_rects(root, final_rect, final_rect);

        assert_eq!(tree.root(), Some(root));
        assert_eq!(tree.len(), 3);
        assert_eq!(tree.get(root).content_rect, final_rect);
        assert_eq!(tree.get(child1).parent, Some(root));
        assert_eq!(tree.preorder(), vec![root, child1, child2]);
    }

    #[test]
    fn hit_test_prefers_topmost_child_and_falls_through_anonymous_boxes() {
        let mut tree = LayoutTree::new();
        let body_rect = Rect {
            x: 0.0,
            y: 0.0,
            width: 400.0,
            height: 200.0,
        };
        let body = tree.push_box(Some(NodeId(1)), LayoutKind::Block, body_rect, body_rect, None);

        let line_rect = Rect {
            x: 0.0,
            y: 0.0,
            width: 400.0,
            height: 40.0,
        };
        let line = tree.push_box(None, LayoutKind::Line, line_rect, line_rect, Some(body));

        // 两个有交叠区域的兄弟，后者（NodeId(3)）画在上面
        let a_rect = Rect {
            x: 10.0,
            y: 10.0,
            width: 50.0,
            height: 20.0,
        };
        let b_rect = Rect {
            x: 40.0,
            y: 10.0,
            width: 50.0,
            height: 20.0,
        };
        tree.push_box(
            Some(NodeId(2)),
            LayoutKind::TextRun("first".into()),
            a_rect,
            a_rect,
            Some(line),
        );
        tree.push_box(
            Some(NodeId(3)),
            LayoutKind::TextRun("second".into()),
            b_rect,
            b_rect,
            Some(line),
        );

        // 溢出 body 底部（y = 220）的子元素依然可见可命中
        let overflow_rect = Rect {
            x: 10.0,
            y: 210.0,
            width: 80.0,
            height: 30.0,
        };
        tree.push_box(
            Some(NodeId(4)),
            LayoutKind::Block,
            overflow_rect,
            overflow_rect,
            Some(body),
        );

        assert_eq!(tree.hit_test(20.0, 15.0), Some(NodeId(2)));
        assert_eq!(tree.hit_test(45.0, 15.0), Some(NodeId(3)));
        // 点在 Line（node: None）空白处，穿透落回父 body
        assert_eq!(tree.hit_test(200.0, 15.0), Some(NodeId(1)));
        // 点在溢出子元素上
        assert_eq!(tree.hit_test(30.0, 220.0), Some(NodeId(4)));
        // 点在所有盒子外
        assert_eq!(tree.hit_test(500.0, 500.0), None);
    }
}
