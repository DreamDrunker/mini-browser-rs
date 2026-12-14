use std::{slice::from_ref, sync::OnceLock};

use crate::{
    css::{ComputedStyle, Declaration, Rule, Selector, Stylesheet},
    dom::{DomTree, NodeId},
};

static UA_STYLESHEET: OnceLock<Stylesheet> = OnceLock::new();

fn default_ua_stylesheet() -> &'static Stylesheet {
    UA_STYLESHEET.get_or_init(|| Stylesheet::parse(include_str!("default_ua.css")))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StyledTree {
    styles: Vec<ComputedStyle>,
}

impl StyledTree {
    pub fn get(&self, id: NodeId) -> &ComputedStyle {
        &self.styles[id.0]
    }
    pub fn compute(dom: &DomTree, author_sheets: &[Stylesheet]) -> Self {
        let mut styles = vec![ComputedStyle::default(); dom.len()];
        let ua_sheet = default_ua_stylesheet();

        for id in dom.preorder() {
            let base = match dom.node(id).parent {
                Some(parent_id) => ComputedStyle::inherit_from(&styles[parent_id.0]),
                None => ComputedStyle::default(),
            };
            let parent_font_size = base.font_size;

            styles[id.0] = match dom.node(id).as_element() {
                None => base,
                Some(el) => {
                    // 应用UA默认样式
                    let s = apply_sheets(base, parent_font_size, dom, id, from_ref(ua_sheet));
                    // 应用作者样式
                    let s = apply_sheets(s, parent_font_size, dom, id, author_sheets);
                    // 行内样式
                    match el.attributes.get("style") {
                        Some(inline) => Declaration::parse_inline(inline)
                            .iter()
                            .fold(s, |acc, decl| {
                                apply_declaration(acc, decl, parent_font_size)
                            }),
                        None => s,
                    }
                }
            }
        }

        Self { styles }
    }
}

fn apply_sheets(
    base: ComputedStyle,
    parent_font_size: f32,
    dom: &DomTree,
    node_id: NodeId,
    sheets: &[Stylesheet],
) -> ComputedStyle {
    let mut matched: Vec<(_, usize, &Rule)> = sheets
        .iter()
        .flat_map(|sheet| &sheet.rules)
        .enumerate()
        .filter_map(|(order, rule)| {
            let specificity = rule
                .selectors
                .iter()
                .filter(|sel| sel.matches(dom, node_id))
                .map(Selector::specificity)
                .max()?;
            Some((specificity, order, rule))
        })
        .collect();

    matched.sort_by_key(|&(spec, order, _)| (spec, order));

    matched
        .into_iter()
        .flat_map(|(_, _, rule)| &rule.declarations)
        .fold(base, |style, decl| {
            apply_declaration(style, decl, parent_font_size)
        })
}

fn apply_declaration(
    mut style: ComputedStyle,
    decl: &Declaration,
    parent_font_size: f32,
) -> ComputedStyle {
    match decl {
        Declaration::Display(v) => style.display = *v,
        Declaration::Width(v) => style.width = Some(*v),
        Declaration::Height(v) => style.height = Some(*v),
        Declaration::Margin(v) => style.margin = *v,
        Declaration::Padding(v) => style.padding = *v,
        Declaration::FlexDirection(v) => style.flex_direction = *v,
        Declaration::JustifyContent(v) => style.justify_content = *v,
        Declaration::AlignItems(v) => style.align_items = *v,
        Declaration::Gap(v) => style.gap = *v,
        Declaration::FlexGrow(v) => style.flex_grow = *v,
        Declaration::Color(v) => style.color = *v,
        Declaration::FontSize(v) => style.font_size = v.resolve(parent_font_size),
        Declaration::FontWeight(v) => style.font_weight = *v,
        Declaration::FontStyle(v) => style.font_style = *v,
        Declaration::BackgroundColor(v) => style.background_color = Some(*v),
        Declaration::Transform(v) => style.transform = *v,
        Declaration::Transition(v) => style.transition = Some(v.clone()),
    }
    style
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::css::{Color, Display, Edges, FontStyle, FontWeight};

    fn find_by_tag(dom: &DomTree, tag: &str) -> NodeId {
        dom.preorder()
            .into_iter()
            .find(|&id| dom.node(id).as_element().is_some_and(|e| e.tag == tag))
            .expect("expected element not found")
    }

    #[test]
    fn applies_ua_defaults_and_inherits_to_text_nodes() {
        let dom = DomTree::parse("<head><title>T</title></head><body><h1><b>Hi</b></h1><a>link</a></body>");
        let styled = StyledTree::compute(&dom, &[]);

        let head = find_by_tag(&dom, "head");
        let body = find_by_tag(&dom, "body");
        let h1 = find_by_tag(&dom, "h1");
        let b = find_by_tag(&dom, "b");
        let text = dom.node(b).children[0];
        let a = find_by_tag(&dom, "a");

        assert_eq!(styled.get(head).display, Display::None);
        assert_eq!(styled.get(body).display, Display::Block);
        assert_eq!(styled.get(body).margin, Edges::all(8.0));

        assert_eq!(styled.get(h1).display, Display::Block);
        assert_eq!(styled.get(h1).font_size, 32.0);
        assert_eq!(styled.get(h1).font_weight, FontWeight::Bold);

        // 文本节点继承 <h1>/<b> 的字号与粗体，但不继承非继承属性 margin
        assert_eq!(styled.get(text).font_size, 32.0);
        assert_eq!(styled.get(text).font_weight, FontWeight::Bold);
        assert_eq!(styled.get(text).margin, Edges::ZERO);

        assert_eq!(styled.get(a).display, Display::Inline);
        assert_eq!(styled.get(a).color, Color::rgb(0, 0, 255));
    }

    #[test]
    fn orders_by_origin_specificity_source_order_and_inline_style() {
        let dom = DomTree::parse(
            r#"<div id="app"><p id="hero" class="card" style="font-style: italic">hi</p><a>go</a></div>"#,
        );
        let sheet1 = Stylesheet::parse(
            r#"
            #hero { color: purple; font-style: normal; }
            .card { color: orange; }
            div p { color: green; }
            p { color: red; }
            a { color: green; }
            "#,
        );
        let sheet2 = Stylesheet::parse(
            r#"
            p, #hero { background-color: yellow; }
            .card { background-color: gray; }
            a { color: red; }
            "#,
        );

        let styled = StyledTree::compute(&dom, &[sheet1, sheet2]);
        let p = find_by_tag(&dom, "p");
        let a = find_by_tag(&dom, "a");

        // #hero 特异性 (1,0,0) 压过 .card / div p / p
        assert_eq!(styled.get(p).color, Color::rgb(128, 0, 128));
        // 逗号分组选择器 p, #hero 取命中的最高特异性 (1,0,0)，击败后面的 .card (0,1,0)
        assert_eq!(styled.get(p).background_color, Some(Color::rgb(255, 255, 0)));
        // 行内 style 压过 #hero 的 font-style: normal
        assert_eq!(styled.get(p).font_style, FontStyle::Italic);
        // Author 样式压过 UA 的蓝色，且后出现样式表 sheet2 覆盖 sheet1
        assert_eq!(styled.get(a).color, Color::rgb(255, 0, 0));
    }

    #[test]
    fn resolves_relative_font_size_against_parent_without_compounding() {
        let dom = DomTree::parse(r#"<div class="p"><div class="c"><span>x</span></div></div>"#);
        let sheet = Stylesheet::parse(
            r#"
            .p { font-size: 20px; }
            .c { font-size: 200%; font-size: 50%; }
            span { font-size: 1.5em; }
            "#,
        );

        let styled = StyledTree::compute(&dom, &[sheet]);
        let c = dom
            .preorder()
            .into_iter()
            .find(|&id| {
                dom.node(id)
                    .as_element()
                    .and_then(|e| e.attributes.get("class"))
                    .is_some_and(|c| c == "c")
            })
            .unwrap();
        let span = find_by_tag(&dom, "span");

        // .c 的 50% 基于父元素 20px（= 10px），不会先乘 200% 再乘 50%
        assert_eq!(styled.get(c).font_size, 10.0);
        // span 的 1.5em 基于 .c 计算完的 10px（= 15px）
        assert_eq!(styled.get(span).font_size, 15.0);
    }

    #[test]
    fn keeps_valid_value_when_later_declaration_is_invalid() {
        let dom = DomTree::parse("<p>hi</p>");
        let sheet = Stylesheet::parse("p { color: red; color: not-a-color; }");
        let styled = StyledTree::compute(&dom, &[sheet]);
        let p = find_by_tag(&dom, "p");

        assert_eq!(styled.get(p).color, Color::rgb(255, 0, 0));
    }
}
