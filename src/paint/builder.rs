use std::iter::successors;

use crate::{
    css::{Color, ComputedStyle, StyledTree},
    dom::{DomTree, NodeId, NodeKind},
    layout::{LayoutId, LayoutKind, LayoutTree},
    paint::command::{DisplayCommand, DisplayTree, LayerId},
};

impl DisplayTree {
    pub fn build(dom: &DomTree, layout: &LayoutTree, styled: &StyledTree) -> Self {
        let commands = match layout.root() {
            None => Vec::new(),
            Some(root_id) => paint_box(root_id, dom, layout, styled),
        };
        Self { commands }
    }
}

fn paint_box(
    box_id: LayoutId,
    dom: &DomTree,
    layout: &LayoutTree,
    styled: &StyledTree,
) -> Vec<DisplayCommand> {
    let layout_box = layout.get(box_id);
    let style = layout_box.node.map(|id| styled.get(id));
    let mut commands = Vec::new();

    match &layout_box.kind {
        LayoutKind::TextRun(text) => {
            if let (Some(node_id), Some(s)) = (layout_box.node, style) {
                commands.push(DisplayCommand::Text {
                    x: layout_box.content_rect.x,
                    y: layout_box.content_rect.y,
                    text: text.clone(),
                    font_size: s.font_size,
                    weight: s.font_weight,
                    style: s.font_style,
                    color: s.color,
                });
                if is_inside_link(node_id, dom) {
                    let y = layout_box.content_rect.bottom() - 1.0;
                    commands.push(DisplayCommand::Line {
                        x1: layout_box.content_rect.x,
                        y1: y,
                        x2: layout_box.content_rect.right(),
                        y2: y,
                        color: s.color,
                        thickness: 1.0,
                    });
                }
            }
        }
        LayoutKind::InlineBlock => {
            if let Some(bg) = style.and_then(|s| s.background_color) {
                commands.push(DisplayCommand::Rect {
                    rect: layout_box.padding_rect,
                    color: bg,
                })
            }
            commands.push(DisplayCommand::Outline {
                rect: layout_box.padding_rect,
                color: Color::BLACK,
                thickness: 1.0,
            });
            if let (Some(node_id), Some(s)) = (layout_box.node, style) {
                let text = control_text(node_id, dom);
                if !text.is_empty() {
                    commands.push(DisplayCommand::Text {
                        x: layout_box.content_rect.x + 4.0,
                        y: layout_box.content_rect.y + 2.0,
                        text,
                        font_size: s.font_size,
                        weight: s.font_weight,
                        style: s.font_style,
                        color: s.color,
                    })
                }
            }
        }
        LayoutKind::Block | LayoutKind::Flex | LayoutKind::AnonymousBlock | LayoutKind::Line => {
            if let Some(bg) = style.and_then(|s| s.background_color) {
                commands.push(DisplayCommand::Rect {
                    rect: layout_box.padding_rect,
                    color: bg,
                });
            }
            for &child_id in &layout_box.children {
                commands.extend(paint_box(child_id, dom, layout, styled));
            }
        }
    }
    if let (Some(node_id), Some(s)) = (layout_box.node, style)
        && needs_transform_layer(s)
    {
        return vec![DisplayCommand::TransformLayer {
            id: LayerId(node_id.0),
            tx: s.transform.tx,
            ty: s.transform.ty,
            children: commands,
        }];
    }
    commands
}

fn is_inside_link(node_id: NodeId, dom: &DomTree) -> bool {
    successors(Some(node_id), |&id| dom.node(id).parent)
        .any(|id| dom.node(id).as_element().is_some_and(|el| el.tag == "a"))
}

fn needs_transform_layer(style: &ComputedStyle) -> bool {
    !style.transform.is_identity()
        || style
            .transition
            .as_ref()
            .is_some_and(|t| t.property == "transform")
}

fn control_text(node_id: NodeId, dom: &DomTree) -> String {
    if let Some(el) = dom.node(node_id).as_element()
        && el.tag == "input"
    {
        return el
            .attributes
            .get("value")
            .map_or(String::new(), |v| v.clone());
    }
    let mut parts = Vec::new();
    for &id in &dom.node(node_id).children {
        match &dom.node(id).kind {
            NodeKind::Text(t) => {
                let trimmed = t.trim();
                if !trimmed.is_empty() {
                    parts.push(trimmed.to_string());
                }
            }
            NodeKind::Element(_) => {
                let sub = control_text(id, dom);
                if !sub.is_empty() {
                    parts.push(sub);
                }
            }
        }
    }
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        css::{FontStyle, FontWeight, Stylesheet},
        layout::{MockMeasurer, Rect},
    };

    fn paint_html(html: &str, css: &str) -> (DomTree, DisplayTree) {
        let dom = DomTree::parse(html);
        let sheet = Stylesheet::parse(css);
        let styled = StyledTree::compute(&dom, &[sheet]);
        let layout = LayoutTree::build(&dom, &styled, &MockMeasurer, 400.0);
        let display = DisplayTree::build(&dom, &layout, &styled);
        (dom, display)
    }

    #[test]
    fn paints_background_on_padding_rect_before_text_and_flattens_containers() {
        let html = r#"<body><div style="background-color: yellow; margin: 10px; padding: 5px"><p>hi</p></div></body>"#;
        let (_, tree) = paint_html(html, "body { margin: 0; } p { margin: 0; }");

        assert_eq!(tree.commands().len(), 2);
        assert_eq!(
            tree.commands()[0],
            DisplayCommand::Rect {
                rect: Rect {
                    x: 10.0,
                    y: 10.0,
                    width: 380.0,
                    height: 30.0,
                },
                color: Color::rgb(255, 255, 0),
            }
        );
        assert!(matches!(
            &tree.commands()[1],
            DisplayCommand::Text { text, x, color, .. }
                if text == "hi" && *x == 15.0 && *color == Color::BLACK
        ));
    }

    #[test]
    fn underlines_nested_text_inside_anchor() {
        let html = r#"<body><a href="/doc"><b>link</b></a></body>"#;
        let (_, tree) = paint_html(html, "body { margin: 0; }");

        assert_eq!(tree.commands().len(), 2);
        let (x, width) = match &tree.commands()[0] {
            DisplayCommand::Text {
                x,
                text,
                weight,
                style,
                color,
                ..
            } => {
                assert_eq!(text, "link");
                assert_eq!(*weight, FontWeight::Bold);
                assert_eq!(*style, FontStyle::Normal);
                assert_eq!(*color, Color::rgb(0, 0, 255));
                (*x, 32.0)
            }
            other => panic!("expected Text command, got {other:?}"),
        };
        assert!(matches!(
            tree.commands()[1],
            DisplayCommand::Line { x1, x2, color, thickness, .. }
                if x1 == x && x2 == x + width && color == Color::rgb(0, 0, 255) && thickness == 1.0
        ));
    }

    #[test]
    fn paints_input_and_nested_button_controls() {
        let html = r#"<body><input value="abc"><input><button><b>Go</b> now</button></body>"#;
        let (_, tree) = paint_html(html, "body { margin: 0; }");

        let cmds = tree.commands();
        assert_eq!(cmds.len(), 8);
        assert!(matches!(cmds[0], DisplayCommand::Rect { .. }));
        assert!(matches!(
            cmds[1],
            DisplayCommand::Outline { color, thickness, .. }
                if color == Color::BLACK && thickness == 1.0
        ));
        assert!(matches!(&cmds[2], DisplayCommand::Text { text, .. } if text == "abc"));

        assert!(matches!(cmds[3], DisplayCommand::Rect { .. }));
        assert!(matches!(cmds[4], DisplayCommand::Outline { .. }));

        assert!(matches!(cmds[5], DisplayCommand::Rect { .. }));
        assert!(matches!(cmds[6], DisplayCommand::Outline { .. }));
        assert!(matches!(&cmds[7], DisplayCommand::Text { text, .. } if text == "Go now"));
    }

    #[test]
    fn promotes_transformed_and_transitioning_elements_into_transform_layers() {
        let html = r#"<body><div id="a" style="background-color: red; transform: translate(12px, 4px)">one</div><section id="b" style="transition: transform 0.5s">two</section></body>"#;
        let (dom, tree) = paint_html(html, "body { margin: 0; }");

        let div_id = dom
            .preorder()
            .into_iter()
            .find(|&id| dom.node(id).as_element().is_some_and(|e| e.tag == "div"))
            .unwrap();
        let section_id = dom
            .preorder()
            .into_iter()
            .find(|&id| dom.node(id).as_element().is_some_and(|e| e.tag == "section"))
            .unwrap();

        assert_eq!(tree.commands().len(), 2);
        match &tree.commands()[0] {
            DisplayCommand::TransformLayer {
                id,
                tx,
                ty,
                children,
            } => {
                assert_eq!(*id, LayerId(div_id.0));
                assert_eq!((*tx, *ty), (12.0, 4.0));
                assert_eq!(children.len(), 2);
                assert!(matches!(
                    children[0],
                    DisplayCommand::Rect { color, .. } if color == Color::rgb(255, 0, 0)
                ));
                assert!(matches!(&children[1], DisplayCommand::Text { text, .. } if text == "one"));
            }
            other => panic!("expected TransformLayer, got {other:?}"),
        }
        match &tree.commands()[1] {
            DisplayCommand::TransformLayer {
                id,
                tx,
                ty,
                children,
            } => {
                assert_eq!(*id, LayerId(section_id.0));
                assert_eq!((*tx, *ty), (0.0, 0.0));
                assert_eq!(children.len(), 1);
                assert!(matches!(&children[0], DisplayCommand::Text { text, .. } if text == "two"));
            }
            other => panic!("expected TransformLayer, got {other:?}"),
        }
    }

    #[test]
    fn returns_empty_display_tree_when_root_is_hidden() {
        let (_, tree) = paint_html(r#"<html style="display: none"><body>hi</body></html>"#, "");
        assert!(tree.is_empty());
    }
}
