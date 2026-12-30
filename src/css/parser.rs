use std::iter::successors;

use crate::{
    css::{
        AlignItems, Color, CompoundSelector, Display, Edges, FlexDirection, FontSize, FontStyle,
        FontWeight, JustifyContent, Selector, Transform, Transition, tokenizer::CssToken,
    },
    dom::{DomTree, NodeKind},
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stylesheet {
    pub rules: Vec<Rule>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub selectors: Vec<Selector>,
    pub declarations: Vec<Declaration>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Declaration {
    Display(Display),
    Width(f32),
    Height(f32),
    Margin(Edges),
    Padding(Edges),
    FlexDirection(FlexDirection),
    JustifyContent(JustifyContent),
    AlignItems(AlignItems),
    Gap(f32),
    FlexGrow(f32),
    Color(Color),
    FontSize(FontSize),
    FontWeight(FontWeight),
    FontStyle(FontStyle),
    BackgroundColor(Color),
    Transform(Transform),
    Transition(Transition),
}

struct Step<'a> {
    rule: Option<Rule>,
    rest: &'a [CssToken],
}

impl<'a> Step<'a> {
    fn emit(rule: Option<Rule>, rest: &'a [CssToken]) -> Self {
        Self { rule, rest }
    }
    fn skip(rest: &'a [CssToken]) -> Self {
        Self { rule: None, rest }
    }
}

impl Stylesheet {
    pub fn from_dom(dom: &DomTree) -> Vec<Self> {
        dom.preorder()
            .into_iter()
            .filter(|&id| dom.node(id).as_element().is_some_and(|e| e.tag == "style"))
            .map(|style_id| {
                let css_text: String = dom
                    .node(style_id)
                    .children
                    .iter()
                    .filter_map(|&child_id| match &dom.node(child_id).kind {
                        NodeKind::Text(t) => Some(t.as_str()),
                        _ => None,
                    })
                    .collect();
                Self::parse(&css_text)
            })
            .collect()
    }
    pub fn parse(input: &str) -> Self {
        let tokens = CssToken::tokenize(input);
        let rules = successors(Self::next_rule(&tokens), |step| Self::next_rule(step.rest))
            .filter_map(|step| step.rule)
            .collect();
        Self { rules }
    }
    fn next_rule(tokens: &[CssToken]) -> Option<Step<'_>> {
        let step = match trim_start_ws(tokens) {
            [] => return None,
            [CssToken::Delim('@'), tail @ ..] => Step::skip(Self::skip_at_rule(tail)),
            [CssToken::RBrace, tail @ ..] => Step::skip(tail),
            rest => Self::read_rule(rest),
        };
        Some(step)
    }
    fn read_rule(rest: &[CssToken]) -> Step<'_> {
        let Some(lbrace) = rest.iter().position(|t| matches!(t, CssToken::LBrace)) else {
            return Step::skip(&[]);
        };
        let (body, next_rest) = Self::split_block(&rest[lbrace + 1..]);
        let selectors = Selector::parse_list(&rest[..lbrace]);
        let declarations = Declaration::parse_list(body);
        let rule = (!selectors.is_empty()).then_some(Rule {
            selectors,
            declarations,
        });
        Step::emit(rule, next_rest)
    }
    fn skip_at_rule(rest: &[CssToken]) -> &[CssToken] {
        rest.iter()
            .enumerate()
            .find_map(|(i, token)| match token {
                CssToken::Semicolon => Some(&rest[i + 1..]),
                CssToken::LBrace => Some(Self::split_block(&rest[i + 1..]).1),
                _ => None,
            })
            .unwrap_or(&[])
    }
    fn split_block(tokens: &[CssToken]) -> (&[CssToken], &[CssToken]) {
        let mut depth: usize = 1;
        for (i, token) in tokens.iter().enumerate() {
            match token {
                CssToken::LBrace => depth += 1,
                CssToken::RBrace => {
                    depth -= 1;
                    if depth == 0 {
                        return (&tokens[..i], &tokens[i + 1..]);
                    }
                }
                _ => {}
            }
        }
        (tokens, &[])
    }
}

impl Selector {
    fn parse_list(tokens: &[CssToken]) -> Vec<Self> {
        tokens
            .split(|t| matches!(t, CssToken::Comma))
            .filter_map(|sel| {
                let parts: Option<Vec<CompoundSelector>> = sel
                    .split(|t| matches!(t, CssToken::Whitespace))
                    .filter(|p| !p.is_empty())
                    .map(Self::parse_compound)
                    .collect();
                let parts = parts?;
                (!parts.is_empty()).then_some(Self { parts })
            })
            .collect()
    }
    pub fn parse_str(input: &str) -> Vec<Self> {
        Self::parse_list(&CssToken::tokenize(input))
    }
    fn parse_compound(tokens: &[CssToken]) -> Option<CompoundSelector> {
        let mut compound = CompoundSelector::default();
        let mut rest = tokens;

        match rest {
            [CssToken::Ident(tag), tail @ ..] => {
                compound.tag = Some(tag.to_ascii_lowercase());
                rest = tail;
            }
            [CssToken::Delim('*'), tail @ ..] => rest = tail,
            _ => {}
        }

        while !rest.is_empty() {
            match rest {
                [CssToken::Hash(id), tail @ ..] => {
                    compound.id = Some(id.clone());
                    rest = tail;
                }
                [CssToken::Delim('.'), CssToken::Ident(class), tail @ ..] => {
                    compound.classes.push(class.clone());
                    rest = tail;
                }
                _ => return None,
            }
        }
        Some(compound)
    }
}

impl Declaration {
    pub fn parse_inline(input: &str) -> Vec<Self> {
        let tokens = CssToken::tokenize(input);
        Self::parse_list(&tokens)
    }
    pub fn parse_list(tokens: &[CssToken]) -> Vec<Self> {
        tokens
            .split(|t| matches!(t, CssToken::Semicolon))
            .filter_map(|decl| {
                let [CssToken::Ident(prop), after_prop @ ..] = trim_start_ws(decl) else {
                    return None;
                };
                let [CssToken::Colon, raw_vals @ ..] = trim_start_ws(after_prop) else {
                    return None;
                };
                let values: Vec<&CssToken> = raw_vals
                    .iter()
                    .filter(|t| !matches!(t, CssToken::Whitespace))
                    .collect();
                Self::from_property(&prop.to_ascii_lowercase(), &values)
            })
            .collect()
    }
    fn from_property(name: &str, values: &[&CssToken]) -> Option<Self> {
        match (name, values) {
            ("display", [CssToken::Ident(s)]) => match s.to_ascii_lowercase().as_str() {
                "block" => Some(Self::Display(Display::Block)),
                "inline" => Some(Self::Display(Display::Inline)),
                "flex" => Some(Self::Display(Display::Flex)),
                "none" => Some(Self::Display(Display::None)),
                _ => None,
            },
            ("width" | "height", [token]) => {
                let px = parse_px(token)?;
                Some(if name == "width" {
                    Self::Width(px)
                } else {
                    Self::Height(px)
                })
            }
            ("margin" | "padding", tokens) => {
                let nums: Option<Vec<f32>> = tokens.iter().map(|t| parse_px(t)).collect();
                let edges = Edges::from_values(&nums?)?;
                Some(if name == "margin" {
                    Self::Margin(edges)
                } else {
                    Self::Padding(edges)
                })
            }
            ("flex-direction", [CssToken::Ident(s)]) => match s.to_ascii_lowercase().as_str() {
                "row" => Some(Self::FlexDirection(FlexDirection::Row)),
                "column" => Some(Self::FlexDirection(FlexDirection::Column)),
                _ => None,
            },
            ("justify-content", [CssToken::Ident(s)]) => match s.to_ascii_lowercase().as_str() {
                "flex-start" => Some(Self::JustifyContent(JustifyContent::FlexStart)),
                "center" => Some(Self::JustifyContent(JustifyContent::Center)),
                "flex-end" => Some(Self::JustifyContent(JustifyContent::FlexEnd)),
                "space-between" => Some(Self::JustifyContent(JustifyContent::SpaceBetween)),
                _ => None,
            },
            ("align-items", [CssToken::Ident(s)]) => match s.to_ascii_lowercase().as_str() {
                "stretch" => Some(Self::AlignItems(AlignItems::Stretch)),
                "flex-start" => Some(Self::AlignItems(AlignItems::FlexStart)),
                "center" => Some(Self::AlignItems(AlignItems::Center)),
                "flex-end" => Some(Self::AlignItems(AlignItems::FlexEnd)),
                _ => None,
            },
            ("gap", [token]) => Some(Self::Gap(parse_px(token)?)),
            ("flex-grow", [CssToken::Number(n)]) if *n >= 0.0 => Some(Self::FlexGrow(*n)),
            ("color" | "background-color", [token]) => {
                let color = match token {
                    CssToken::Ident(s) => Color::parse(s)?,
                    CssToken::Hash(hex) => Color::from_hex(hex)?,
                    _ => return None,
                };
                Some(if name == "color" {
                    Self::Color(color)
                } else {
                    Self::BackgroundColor(color)
                })
            }
            ("font-size", [token]) => match token {
                CssToken::Dimension(v, u) if u == "px" => Some(Self::FontSize(FontSize::Px(*v))),
                CssToken::Dimension(v, u) if u == "em" => Some(Self::FontSize(FontSize::Em(*v))),
                CssToken::Percentage(v) => Some(Self::FontSize(FontSize::Percent(*v))),
                CssToken::Number(v) if *v == 0.0 => Some(Self::FontSize(FontSize::Px(0.0))),
                _ => None,
            },
            ("font-weight", [CssToken::Ident(s)]) => match s.to_ascii_lowercase().as_str() {
                "normal" => Some(Self::FontWeight(FontWeight::Normal)),
                "bold" => Some(Self::FontWeight(FontWeight::Bold)),
                _ => None,
            },
            ("font-weight", [CssToken::Number(n)]) => Some(Self::FontWeight(if *n >= 600.0 {
                FontWeight::Bold
            } else {
                FontWeight::Normal
            })),
            ("font-style", [CssToken::Ident(s)]) => match s.to_ascii_lowercase().as_str() {
                "normal" => Some(Self::FontStyle(FontStyle::Normal)),
                "italic" => Some(Self::FontStyle(FontStyle::Italic)),
                _ => None,
            },
            ("transform", [CssToken::Ident(s)]) if s.eq_ignore_ascii_case("none") => {
                Some(Self::Transform(Transform::IDENTITY))
            }
            ("transform", [CssToken::Ident(f), CssToken::LParen, x, CssToken::RParen])
                if f.eq_ignore_ascii_case("translate") =>
            {
                Some(Self::Transform(Transform {
                    tx: parse_px(x)?,
                    ty: 0.0,
                }))
            }
            (
                "transform",
                [
                    CssToken::Ident(f),
                    CssToken::LParen,
                    x,
                    CssToken::Comma,
                    y,
                    CssToken::RParen,
                ],
            ) if f.eq_ignore_ascii_case("translate") => Some(Self::Transform(Transform {
                tx: parse_px(x)?,
                ty: parse_px(y)?,
            })),
            ("transition", [CssToken::Ident(prop), CssToken::Dimension(v, unit)]) => {
                let duration_secs = match unit.as_str() {
                    "s" => *v,
                    "ms" => *v / 1000.0,
                    _ => return None,
                };
                Some(Self::Transition(Transition {
                    property: prop.to_ascii_lowercase(),
                    duration_secs,
                }))
            }
            _ => None,
        }
    }
}

fn trim_start_ws(tokens: &[CssToken]) -> &[CssToken] {
    let start = tokens
        .iter()
        .position(|t| !matches!(t, CssToken::Whitespace))
        .map_or(tokens.len(), |pos| pos);
    &tokens[start..]
}

fn parse_px(token: &CssToken) -> Option<f32> {
    match token {
        CssToken::Dimension(v, u) if u == "px" => Some(*v),
        CssToken::Number(v) if *v == 0.0 => Some(0.0),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_grouped_compound_and_descendant_selectors() {
        let sheet = Stylesheet::parse("DIV#Main.card.active p, * { display: block; }");
        assert_eq!(sheet.rules.len(), 1);
        assert_eq!(
            sheet.rules[0].selectors,
            vec![
                Selector {
                    parts: vec![
                        CompoundSelector {
                            tag: Some("div".into()),
                            id: Some("Main".into()),
                            classes: vec!["card".into(), "active".into()],
                        },
                        CompoundSelector {
                            tag: Some("p".into()),
                            ..Default::default()
                        },
                    ],
                },
                Selector {
                    parts: vec![CompoundSelector::default()],
                },
            ]
        );
        assert_eq!(
            sheet.rules[0].declarations,
            vec![Declaration::Display(Display::Block)]
        );
    }

    #[test]
    fn parses_layout_flex_text_color_and_animation_declarations() {
        let css = r#"
            .box {
                display: flex;
                width: 200px;
                height: 0;
                margin: 10px 20px;
                padding: 4px;
                flex-direction: column;
                justify-content: space-between;
                align-items: center;
                gap: 8px;
                flex-grow: 2;
                color: #0f8;
                background-color: lightblue;
                font-size: 1.5em;
                font-weight: 700;
                font-style: italic;
                transform: translate(10px, -20px);
                transition: transform 500ms;
            }
        "#;
        let sheet = Stylesheet::parse(css);
        assert_eq!(sheet.rules.len(), 1);
        assert_eq!(
            sheet.rules[0].declarations,
            vec![
                Declaration::Display(Display::Flex),
                Declaration::Width(200.0),
                Declaration::Height(0.0),
                Declaration::Margin(Edges {
                    top: 10.0,
                    right: 20.0,
                    bottom: 10.0,
                    left: 20.0,
                }),
                Declaration::Padding(Edges::all(4.0)),
                Declaration::FlexDirection(FlexDirection::Column),
                Declaration::JustifyContent(JustifyContent::SpaceBetween),
                Declaration::AlignItems(AlignItems::Center),
                Declaration::Gap(8.0),
                Declaration::FlexGrow(2.0),
                Declaration::Color(Color::rgb(0x00, 0xff, 0x88)),
                Declaration::BackgroundColor(Color::rgb(173, 216, 230)),
                Declaration::FontSize(FontSize::Em(1.5)),
                Declaration::FontWeight(FontWeight::Bold),
                Declaration::FontStyle(FontStyle::Italic),
                Declaration::Transform(Transform {
                    tx: 10.0,
                    ty: -20.0,
                }),
                Declaration::Transition(Transition {
                    property: "transform".into(),
                    duration_secs: 0.5,
                }),
            ]
        );
    }

    #[test]
    fn parses_inline_style_and_skips_invalid_declarations() {
        let decls = Declaration::parse_inline(
            "color: red; color: banana; box-shadow: 0 0 4px black; oops; transform: translate(12px); font-size: 80%",
        );
        assert_eq!(
            decls,
            vec![
                Declaration::Color(Color::rgb(255, 0, 0)),
                Declaration::Transform(Transform { tx: 12.0, ty: 0.0 }),
                Declaration::FontSize(FontSize::Percent(80.0)),
            ]
        );
    }

    #[test]
    fn skips_at_rules_stray_braces_and_unsupported_selectors() {
        let css = r#"
            @import "reset.css";
            @media (max-width: 600px) {
                .hidden { display: none; }
            }
            }
            a:hover, div > p { color: red; }
            h1 { color: #ff0000; transform: none }
        "#;
        let sheet = Stylesheet::parse(css);
        assert_eq!(sheet.rules.len(), 1);
        assert_eq!(
            sheet.rules[0].selectors,
            vec![Selector {
                parts: vec![CompoundSelector {
                    tag: Some("h1".into()),
                    ..Default::default()
                }],
            }]
        );
        assert_eq!(
            sheet.rules[0].declarations,
            vec![
                Declaration::Color(Color::rgb(255, 0, 0)),
                Declaration::Transform(Transform::IDENTITY),
            ]
        );
    }

    #[test]
    fn handles_unclosed_rule_block_at_eof() {
        let sheet = Stylesheet::parse("p { display: none; font-weight: bold");
        assert_eq!(sheet.rules.len(), 1);
        assert_eq!(
            sheet.rules[0].declarations,
            vec![
                Declaration::Display(Display::None),
                Declaration::FontWeight(FontWeight::Bold),
            ]
        );
    }
}
