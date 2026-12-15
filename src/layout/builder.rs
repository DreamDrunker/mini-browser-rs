use crate::{
    css::{Display, StyledTree},
    dom::{DomTree, NodeId},
    layout::{LayoutId, LayoutTree, TextMeasurer},
};

pub(super) struct LayoutBuilder<'a> {
    pub(super) tree: LayoutTree,
    pub(super) dom: &'a DomTree,
    pub(super) styled: &'a StyledTree,
    pub(super) measurer: &'a dyn TextMeasurer,
}

impl LayoutTree {
    pub fn build(
        dom: &DomTree,
        styled: &StyledTree,
        measurer: &dyn TextMeasurer,
        viewport_width: f32,
    ) -> Self {
        let mut builder = LayoutBuilder::new(dom, styled, measurer);
        if let Some(root_id) = dom.root() {
            builder.layout_node(root_id, None, 0.0, 0.0, viewport_width);
        }
        builder.finish()
    }
}

impl<'a> LayoutBuilder<'a> {
    pub(super) fn new(
        dom: &'a DomTree,
        styled: &'a StyledTree,
        measurer: &'a dyn TextMeasurer,
    ) -> Self {
        Self {
            tree: LayoutTree::new(),
            dom,
            styled,
            measurer,
        }
    }
    pub(super) fn finish(self) -> LayoutTree {
        self.tree
    }
    pub(super) fn layout_node(
        &mut self,
        node_id: NodeId,
        parent: Option<LayoutId>,
        origin_x: f32,
        origin_y: f32,
        containing_width: f32,
    ) -> f32 {
        match self.styled.get(node_id).display {
            Display::None => 0.0,
            Display::Block | Display::Flex | Display::Inline => {
                self.layout_block(node_id, parent, origin_x, origin_y, containing_width)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        css::Stylesheet,
        dom::NodeKind,
        layout::{LayoutKind, MockMeasurer, Rect},
    };

    fn build_layout(html: &str, css: &str, viewport_width: f32) -> (DomTree, LayoutTree) {
        let dom = DomTree::parse(html);
        let sheet = Stylesheet::parse(css);
        let styled = StyledTree::compute(&dom, &[sheet]);
        let layout = LayoutTree::build(&dom, &styled, &MockMeasurer, viewport_width);
        (dom, layout)
    }

    fn find_box_by_tag(dom: &DomTree, tree: &LayoutTree, tag: &str) -> LayoutId {
        tree.preorder()
            .into_iter()
            .find(|&id| {
                tree.get(id)
                    .node
                    .and_then(|n| dom.node(n).as_element())
                    .is_some_and(|el| el.tag == tag)
            })
            .unwrap()
    }

    #[test]
    fn layouts_bfc_box_model_and_stacks_siblings_vertically() {
        let html = r#"<body><div id="a">hi</div><section id="b">ok</section></body>"#;
        let css = r#"
            body { margin: 10px; }
            #a { margin: 5px 10px; padding: 4px 6px; height: 30px; }
            #b { width: 120px; padding: 10px; }
        "#;
        let (dom, tree) = build_layout(html, css, 200.0);

        let html_box = tree.get(find_box_by_tag(&dom, &tree, "html"));
        let body_box = tree.get(find_box_by_tag(&dom, &tree, "body"));
        let div_box = tree.get(find_box_by_tag(&dom, &tree, "div"));
        let section_box = tree.get(find_box_by_tag(&dom, &tree, "section"));

        assert_eq!(
            div_box.content_rect,
            Rect {
                x: 26.0,
                y: 19.0,
                width: 148.0,
                height: 30.0,
            }
        );
        assert_eq!(
            div_box.padding_rect,
            Rect {
                x: 20.0,
                y: 15.0,
                width: 160.0,
                height: 38.0,
            }
        );
        assert_eq!(
            section_box.content_rect,
            Rect {
                x: 20.0,
                y: 68.0,
                width: 120.0,
                height: 20.0,
            }
        );
        assert_eq!(
            section_box.padding_rect,
            Rect {
                x: 10.0,
                y: 58.0,
                width: 140.0,
                height: 40.0,
            }
        );
        assert_eq!(body_box.content_rect.height, 88.0);
        assert_eq!(html_box.content_rect.height, 108.0);
    }

    #[test]
    fn prunes_head_and_display_none_subtrees() {
        let html = r#"
            <html>
                <head><title>T</title><style>p { color: red; }</style></head>
                <body>
                    <div style="display: none"><p>gone</p></div>
                    <p>visible</p>
                </body>
            </html>
        "#;
        let (dom, tree) = build_layout(html, "", 400.0);

        let tags: Vec<&str> = tree
            .preorder()
            .into_iter()
            .filter_map(|id| tree.get(id).node)
            .filter_map(|n| dom.node(n).as_element())
            .map(|el| el.tag.as_str())
            .collect();
        assert_eq!(tags, vec!["html", "body", "p"]);

        let runs: Vec<&str> = tree
            .preorder()
            .into_iter()
            .filter_map(|id| match &tree.get(id).kind {
                LayoutKind::TextRun(word) => Some(word.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(runs, vec!["visible"]);
    }

    #[test]
    fn wraps_mixed_inline_and_block_in_anonymous_blocks_while_ignoring_whitespace() {
        let html = "<body>\n  <div>hello <b>world</b><p>mid</p>tail</div>\n  <section>\n    <p>a</p>\n    <p>b</p>\n  </section>\n</body>";
        let css = "body { margin: 0; } p { margin: 0; }";
        let (dom, tree) = build_layout(html, css, 400.0);

        let div_box = tree.get(find_box_by_tag(&dom, &tree, "div"));
        assert_eq!(div_box.children.len(), 3);

        let c0 = tree.get(div_box.children[0]);
        let c1 = tree.get(div_box.children[1]);
        let c2 = tree.get(div_box.children[2]);
        assert_eq!(c0.kind, LayoutKind::AnonymousBlock);
        assert_eq!(c0.node, None);
        assert_eq!(c0.content_rect.y, 0.0);
        assert_eq!(c0.content_rect.height, 20.0);

        assert_eq!(c1.kind, LayoutKind::Block);
        assert_eq!(c1.content_rect.y, 20.0);
        assert_eq!(c1.content_rect.height, 20.0);

        assert_eq!(c2.kind, LayoutKind::AnonymousBlock);
        assert_eq!(c2.node, None);
        assert_eq!(c2.content_rect.y, 40.0);
        assert_eq!(c2.content_rect.height, 20.0);

        let section_box = tree.get(find_box_by_tag(&dom, &tree, "section"));
        assert_eq!(section_box.children.len(), 2);
        assert!(
            section_box
                .children
                .iter()
                .all(|&id| tree.get(id).kind == LayoutKind::Block)
        );
    }

    #[test]
    fn clamps_auto_width_to_zero_and_marks_flex_containers() {
        let html = r#"<body><div style="margin: 30px; padding: 30px">x</div><section style="display: flex"><p>item</p></section></body>"#;
        let (dom, tree) = build_layout(html, "body { margin: 0; }", 50.0);

        let div_box = tree.get(find_box_by_tag(&dom, &tree, "div"));
        assert_eq!(div_box.content_rect.width, 0.0);

        let section_box = tree.get(find_box_by_tag(&dom, &tree, "section"));
        assert_eq!(section_box.kind, LayoutKind::Flex);
        assert_eq!(section_box.children.len(), 1);
    }

    #[test]
    fn hit_tests_text_padding_and_falls_through_anonymous_block() {
        let html = r#"<body><div style="padding: 20px">hi<p style="margin: 0">sub</p></div></body>"#;
        let (dom, tree) = build_layout(html, "body { margin: 0; }", 200.0);

        let div_node = tree.get(find_box_by_tag(&dom, &tree, "div")).node.unwrap();
        let p_node = tree.get(find_box_by_tag(&dom, &tree, "p")).node.unwrap();

        let hit_hi = tree.hit_test(25.0, 28.0).unwrap();
        assert!(matches!(&dom.node(hit_hi).kind, NodeKind::Text(t) if t == "hi"));

        assert_eq!(tree.hit_test(100.0, 28.0), Some(div_node));
        assert_eq!(tree.hit_test(5.0, 5.0), Some(div_node));

        let hit_sub = tree.hit_test(25.0, 48.0).unwrap();
        assert!(matches!(&dom.node(hit_sub).kind, NodeKind::Text(t) if t == "sub"));
        assert_eq!(tree.hit_test(100.0, 48.0), Some(p_node));
    }
}
