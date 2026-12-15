use std::mem::take;

use crate::{
    css::{Display, StyledTree},
    dom::{DomTree, NodeId, NodeKind},
    layout::{LayoutId, LayoutKind, Rect, builder::LayoutBuilder},
};

enum ChildGroup {
    Block(NodeId),
    Inline(Vec<NodeId>),
}

fn is_whitespace_text(id: NodeId, dom: &DomTree) -> bool {
    matches!(&dom.node(id).kind, NodeKind::Text(t) if t.trim().is_empty())
}

fn group_children(children: &[NodeId], dom: &DomTree, styled: &StyledTree) -> Vec<ChildGroup> {
    let mut groups = Vec::new();
    let mut inline_buf = Vec::new();

    for &id in children {
        match styled.get(id).display {
            Display::None => {}
            Display::Block | Display::Flex => {
                match !inline_buf.iter().all(|&n| is_whitespace_text(n, dom)) {
                    true => groups.push(ChildGroup::Inline(take(&mut inline_buf))),
                    false => inline_buf.clear(),
                }
                groups.push(ChildGroup::Block(id));
            }
            Display::Inline => inline_buf.push(id),
        }
    }
    if !inline_buf.iter().all(|&n| is_whitespace_text(n, dom)) {
        groups.push(ChildGroup::Inline(inline_buf));
    }
    groups
}

impl LayoutBuilder<'_> {
    pub(super) fn layout_block(
        &mut self,
        node_id: NodeId,
        parent: Option<LayoutId>,
        origin_x: f32,
        origin_y: f32,
        containing_width: f32,
    ) -> f32 {
        let style = self.styled.get(node_id);
        let kind = match style.display {
            Display::Flex => LayoutKind::Flex,
            _ => LayoutKind::Block,
        };
        let box_id = self
            .tree
            .push_box(Some(node_id), kind, Rect::ZERO, Rect::ZERO, parent);

        let content_x = origin_x + style.margin.left + style.padding.left;
        let content_y = origin_y + style.margin.top + style.padding.top;
        let auto_width = (containing_width
            - style.margin.left
            - style.margin.right
            - style.padding.left
            - style.padding.right)
            .max(0.0);
        let content_width = style.width.map_or(auto_width, |width| width);
        let groups = group_children(&self.dom.node(node_id).children, self.dom, self.styled);
        let children_height = match groups.as_slice() {
            [] => 0.0,
            [ChildGroup::Inline(inline_nodes)] => {
                self.layout_inline(box_id, inline_nodes, content_x, content_y, content_width)
            }
            items => {
                let mut cursor_y = content_y;
                for group in items {
                    cursor_y += match group {
                        ChildGroup::Block(child_id) => self.layout_node(
                            *child_id,
                            Some(box_id),
                            content_x,
                            cursor_y,
                            content_width,
                        ),
                        ChildGroup::Inline(inline_nodes) => self.layout_anonymous_block(
                            box_id,
                            inline_nodes,
                            content_x,
                            cursor_y,
                            content_width,
                        ),
                    }
                }
                cursor_y - content_y
            }
        };
        let content_height = style.height.map_or(children_height, |height| height);
        let content_rect = Rect {
            x: content_x,
            y: content_y,
            width: content_width,
            height: content_height,
        };
        let padding_rect = content_rect.expand(style.padding);
        self.tree.set_rects(box_id, content_rect, padding_rect);
        style.margin.top + padding_rect.height + style.margin.bottom
    }
    fn layout_anonymous_block(
        &mut self,
        parent: LayoutId,
        nodes: &[NodeId],
        origin_x: f32,
        origin_y: f32,
        width: f32,
    ) -> f32 {
        let anon_id = self.tree.push_box(
            None,
            LayoutKind::AnonymousBlock,
            Rect::ZERO,
            Rect::ZERO,
            Some(parent),
        );
        let height = self.layout_inline(anon_id, nodes, origin_x, origin_y, width);
        let rect = Rect {
            x: origin_x,
            y: origin_y,
            width,
            height,
        };
        self.tree.set_rects(anon_id, rect, rect);
        height
    }
}
