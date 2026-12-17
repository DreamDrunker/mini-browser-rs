use std::mem::take;

use crate::{
    css::{Display, StyledTree},
    dom::{DomTree, NodeId, NodeKind},
    layout::{LayoutId, LayoutKind, LayoutTree, Rect, TextMeasurer, builder::LayoutBuilder},
};

const LINE_HEIGHT_RATIO: f32 = 1.25;
const DEFAULT_INPUT_WIDTH: f32 = 200.0;

enum InlineItem {
    Box {
        node: NodeId,
        kind: LayoutKind,
        width: f32,
        ascent: f32,
        descent: f32,
        space_after: f32,
    },
    LineBreak(f32),
}

struct PlacedItem {
    node: NodeId,
    kind: LayoutKind,
    x_offset: f32,
    width: f32,
    ascent: f32,
    descent: f32,
}

struct BrokenLine {
    items: Vec<PlacedItem>,
    min_height: f32,
}

fn collect_items(
    nodes: &[NodeId],
    dom: &DomTree,
    styled: &StyledTree,
    measurer: &dyn TextMeasurer,
) -> Vec<InlineItem> {
    let mut items = Vec::new();
    for &id in nodes {
        let style = styled.get(id);
        if style.display == Display::None {
            continue;
        }
        match &dom.node(id).kind {
            NodeKind::Text(text) => {
                let space =
                    measurer.space_width(style.font_size, style.font_weight, style.font_style);
                for word in text.split_whitespace() {
                    let m = measurer.measure(
                        word,
                        style.font_size,
                        style.font_weight,
                        style.font_style,
                    );
                    items.push(InlineItem::Box {
                        node: id,
                        kind: LayoutKind::TextRun(word.into()),
                        width: m.width,
                        ascent: m.ascent,
                        descent: m.descent,
                        space_after: space,
                    })
                }
            }
            NodeKind::Element(el) => match el.tag.as_str() {
                "br" => {
                    let m =
                        measurer.measure(" ", style.font_size, style.font_weight, style.font_style);
                    items.push(InlineItem::LineBreak(m.line_height() * LINE_HEIGHT_RATIO))
                }
                "input" | "button" => {
                    let m =
                        measurer.measure(" ", style.font_size, style.font_weight, style.font_style);
                    let width = style.width.map_or(DEFAULT_INPUT_WIDTH, |width| width);
                    let height = style.height.map_or(m.line_height(), |height| height);
                    items.push(InlineItem::Box {
                        node: id,
                        kind: LayoutKind::InlineBlock,
                        width,
                        ascent: height * 0.8,
                        descent: height * 0.2,
                        space_after: m.width,
                    })
                }
                _ => items.extend(collect_items(&dom.node(id).children, dom, styled, measurer)),
            },
        }
    }
    items
}

fn break_into_lines(items: Vec<InlineItem>, max_width: f32) -> Vec<BrokenLine> {
    let mut lines = Vec::new();
    let mut current: Vec<PlacedItem> = Vec::new();
    let mut cursor_x = 0.0;
    let mut pending_space = 0.0;

    for item in items {
        match item {
            InlineItem::LineBreak(min_height) => {
                lines.push(BrokenLine {
                    items: take(&mut current),
                    min_height,
                });
                cursor_x = 0.0;
                pending_space = 0.0;
            }
            InlineItem::Box {
                node,
                kind,
                width,
                ascent,
                descent,
                space_after,
            } => {
                if !current.is_empty() && cursor_x + pending_space + width > max_width {
                    lines.push(BrokenLine {
                        items: take(&mut current),
                        min_height: 0.0,
                    });
                    cursor_x = 0.0;
                    pending_space = 0.0;
                }
                let x_offset = if current.is_empty() {
                    0.0
                } else {
                    cursor_x + pending_space
                };
                current.push(PlacedItem {
                    node,
                    kind,
                    x_offset,
                    width,
                    ascent,
                    descent,
                });
                cursor_x = x_offset + width;
                pending_space = space_after;
            }
        }
    }
    if !current.is_empty() {
        lines.push(BrokenLine {
            items: current,
            min_height: 0.0,
        })
    }
    lines
}

impl LayoutBuilder<'_> {
    fn emit_line(
        &mut self,
        parent: LayoutId,
        line: BrokenLine,
        origin_x: f32,
        line_y: f32,
        max_width: f32,
    ) -> f32 {
        if line.items.is_empty() {
            let rect = Rect {
                x: origin_x,
                y: line_y,
                width: max_width,
                height: line.min_height,
            };
            self.tree
                .push_box(None, LayoutKind::Line, rect, rect, Some(parent));
            return line.min_height;
        }
        let max_ascent = line.items.iter().map(|i| i.ascent).fold(0.0, f32::max);
        let max_descent = line.items.iter().map(|i| i.descent).fold(0.0, f32::max);
        let baseline_y = line_y + LINE_HEIGHT_RATIO * max_ascent;
        let line_height = (LINE_HEIGHT_RATIO * (max_ascent + max_descent)).max(line.min_height);
        let line_rect = Rect {
            x: origin_x,
            y: line_y,
            width: max_width,
            height: line_height,
        };
        let line_id =
            self.tree
                .push_box(None, LayoutKind::Line, line_rect, line_rect, Some(parent));
        for item in line.items {
            let rect = Rect {
                x: origin_x + item.x_offset,
                y: baseline_y - item.ascent,
                width: item.width,
                height: item.ascent + item.descent,
            };
            self.tree
                .push_box(Some(item.node), item.kind, rect, rect, Some(line_id));
        }
        line_height
    }
    pub(super) fn layout_inline(
        &mut self,
        parent: LayoutId,
        nodes: &[NodeId],
        origin_x: f32,
        origin_y: f32,
        max_width: f32,
    ) -> f32 {
        let items = collect_items(nodes, self.dom, self.styled, self.measurer);
        let lines = break_into_lines(items, max_width);
        let mut cursor_y = origin_y;
        for line in lines {
            cursor_y += self.emit_line(parent, line, origin_x, cursor_y, max_width);
        }
        cursor_y - origin_y
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::MockMeasurer;

    fn run_inline(
        html: &str,
        origin_x: f32,
        origin_y: f32,
        max_width: f32,
    ) -> (LayoutTree, LayoutId, f32) {
        let dom = DomTree::parse(html);
        let styled = StyledTree::compute(&dom, &[]);
        let p_id = dom
            .preorder()
            .into_iter()
            .find(|&id| dom.node(id).as_element().is_some_and(|e| e.tag == "p"))
            .unwrap();
        let mut builder = LayoutBuilder::new(&dom, &styled, &MockMeasurer);
        let root =
            builder
                .tree
                .push_box(Some(p_id), LayoutKind::Block, Rect::ZERO, Rect::ZERO, None);
        let height = builder.layout_inline(
            root,
            &dom.node(p_id).children,
            origin_x,
            origin_y,
            max_width,
        );
        (builder.finish(), root, height)
    }

    #[test]
    fn wraps_words_collapses_whitespace_and_ignores_trailing_space() {
        let (tree, root, height) = run_inline("<p>  hi   all   go  </p>", 10.0, 20.0, 48.0);
        let lines = &tree.get(root).children;
        assert_eq!(lines.len(), 2);
        assert_eq!(height, 40.0);

        let line0 = tree.get(lines[0]);
        assert_eq!(
            line0.content_rect,
            Rect {
                x: 10.0,
                y: 20.0,
                width: 48.0,
                height: 20.0,
            }
        );
        assert_eq!(line0.children.len(), 2);
        let hi = tree.get(line0.children[0]);
        let all = tree.get(line0.children[1]);
        assert_eq!(hi.kind, LayoutKind::TextRun("hi".into()));
        assert_eq!(hi.content_rect.x, 10.0);
        assert_eq!(all.kind, LayoutKind::TextRun("all".into()));
        assert_eq!(all.content_rect.x, 34.0);

        let line1 = tree.get(lines[1]);
        assert_eq!(line1.content_rect.y, 40.0);
        assert_eq!(line1.children.len(), 1);
        let go = tree.get(line1.children[0]);
        assert_eq!(go.kind, LayoutKind::TextRun("go".into()));
        assert_eq!(go.content_rect.x, 10.0);
    }

    #[test]
    fn places_oversized_word_on_empty_line_without_looping() {
        let (tree, root, height) = run_inline("<p>superlong ok</p>", 0.0, 0.0, 30.0);
        let lines = &tree.get(root).children;
        assert_eq!(lines.len(), 2);
        assert_eq!(height, 40.0);

        let first = tree.get(tree.get(lines[0]).children[0]);
        assert_eq!(first.kind, LayoutKind::TextRun("superlong".into()));
        assert_eq!(first.content_rect.x, 0.0);
        assert_eq!(first.content_rect.width, 72.0);

        let second = tree.get(tree.get(lines[1]).children[0]);
        assert_eq!(second.kind, LayoutKind::TextRun("ok".into()));
        assert_eq!(second.content_rect.x, 0.0);
    }

    #[test]
    fn aligns_mixed_font_sizes_on_shared_baseline() {
        let (tree, root, height) = run_inline(
            r#"<p>small <span style="font-size: 32px">BIG</span></p>"#,
            0.0,
            10.0,
            400.0,
        );
        let lines = &tree.get(root).children;
        assert_eq!(lines.len(), 1);
        assert_eq!(height, 40.0);

        let line = tree.get(lines[0]);
        assert_eq!(line.children.len(), 2);
        let small = tree.get(line.children[0]);
        let big = tree.get(line.children[1]);

        let small_baseline = small.content_rect.y + 12.8;
        let big_baseline = big.content_rect.y + 25.6;
        assert!((small_baseline - 42.0).abs() < 1e-4);
        assert!((big_baseline - 42.0).abs() < 1e-4);
    }

    #[test]
    fn breaks_lines_on_br_and_preserves_empty_line_height() {
        let (tree, root, height) = run_inline("<p>first<br><br>second</p>", 0.0, 0.0, 400.0);
        let lines = &tree.get(root).children;
        assert_eq!(lines.len(), 3);
        assert_eq!(height, 60.0);

        let line0 = tree.get(lines[0]);
        let line1 = tree.get(lines[1]);
        let line2 = tree.get(lines[2]);
        assert_eq!(line0.children.len(), 1);
        assert_eq!(line1.children.len(), 0);
        assert_eq!(line1.content_rect.y, 20.0);
        assert_eq!(line1.content_rect.height, 20.0);
        assert_eq!(line2.children.len(), 1);
        assert_eq!(line2.content_rect.y, 40.0);
    }

    #[test]
    fn layouts_inline_blocks_and_skips_display_none() {
        let (tree, root, height) = run_inline(
            r#"<p>a <span style="display: none">hidden <b>deep</b></span><input><button style="width: 80px; height: 30px">Go</button></p>"#,
            0.0,
            0.0,
            400.0,
        );
        let lines = &tree.get(root).children;
        assert_eq!(lines.len(), 1);
        assert_eq!(height, 37.5);

        let children = &tree.get(lines[0]).children;
        assert_eq!(children.len(), 3);

        let a = tree.get(children[0]);
        let input = tree.get(children[1]);
        let button = tree.get(children[2]);

        assert_eq!(a.kind, LayoutKind::TextRun("a".into()));
        assert_eq!(a.content_rect.x, 0.0);

        assert_eq!(input.kind, LayoutKind::InlineBlock);
        assert_eq!(input.content_rect.x, 16.0);
        assert_eq!(input.content_rect.width, 200.0);
        assert_eq!(input.content_rect.height, 16.0);

        assert_eq!(button.kind, LayoutKind::InlineBlock);
        assert_eq!(button.content_rect.x, 224.0);
        assert_eq!(button.content_rect.width, 80.0);
        assert_eq!(button.content_rect.height, 30.0);
    }
}
