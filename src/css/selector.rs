use std::iter::successors;

use crate::dom::{DomTree, NodeId};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Specificity(pub u16, pub u16, pub u16);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompoundSelector {
    pub id: Option<String>,
    pub classes: Vec<String>,
    pub tag: Option<String>,
}

impl CompoundSelector {
    pub fn specificity(&self) -> Specificity {
        let id = u16::from(self.id.is_some());
        let tag = u16::from(self.tag.is_some());
        let classes = self.classes.len() as u16;
        Specificity(id, classes, tag)
    }

    pub fn matches(&self, dom: &DomTree, node_id: NodeId) -> bool {
        let Some(el) = dom.node(node_id).as_element() else {
            return false;
        };
        if let Some(tag) = &self.tag
            && el.tag != *tag
        {
            return false;
        }
        if let Some(id) = &self.id
            && el.attributes.get("id") != Some(id)
        {
            return false;
        }
        self.classes.iter().all(|want| {
            el.attributes
                .get("class")
                .is_some_and(|raw| raw.split_whitespace().any(|cls| cls == want))
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selector {
    pub parts: Vec<CompoundSelector>,
}

impl Selector {
    pub fn specificity(&self) -> Specificity {
        self.parts
            .iter()
            .map(CompoundSelector::specificity)
            .fold(Specificity(0, 0, 0), |acc, s| {
                Specificity(acc.0 + s.0, acc.1 + s.1, acc.2 + s.2)
            })
    }
    pub fn matches(&self, dom: &DomTree, node_id: NodeId) -> bool {
        let Some((target, ancestors)) = self.parts.split_last() else {
            return false;
        };
        if !target.matches(dom, node_id) {
            return false;
        }

        let mut cursor = dom.node(node_id).parent;
        for part in ancestors.iter().rev() {
            let Some(matched_id) =
                successors(cursor, |&id| dom.node(id).parent).find(|&id| part.matches(dom, id))
            else {
                return false;
            };
            cursor = dom.node(matched_id).parent
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find_by_tag(dom: &DomTree, tag: &str) -> NodeId {
        dom.preorder()
            .into_iter()
            .find(|&id| dom.node(id).as_element().is_some_and(|e| e.tag == tag))
            .expect("expected element not found")
    }

    #[test]
    fn computes_and_orders_specificity() {
        let universal = Selector {
            parts: vec![CompoundSelector::default()],
        };
        let two_tags = Selector {
            parts: vec![
                CompoundSelector {
                    tag: Some("div".into()),
                    ..Default::default()
                },
                CompoundSelector {
                    tag: Some("p".into()),
                    ..Default::default()
                },
            ],
        };
        let one_class = Selector {
            parts: vec![CompoundSelector {
                classes: vec!["card".into()],
                ..Default::default()
            }],
        };
        let two_classes_one_tag = Selector {
            parts: vec![CompoundSelector {
                tag: Some("div".into()),
                classes: vec!["card".into(), "active".into()],
                ..Default::default()
            }],
        };
        let one_id = Selector {
            parts: vec![CompoundSelector {
                id: Some("main".into()),
                ..Default::default()
            }],
        };

        assert_eq!(universal.specificity(), Specificity(0, 0, 0));
        assert_eq!(two_tags.specificity(), Specificity(0, 0, 2));
        assert_eq!(one_class.specificity(), Specificity(0, 1, 0));
        assert_eq!(two_classes_one_tag.specificity(), Specificity(0, 2, 1));
        assert_eq!(one_id.specificity(), Specificity(1, 0, 0));

        assert!(universal.specificity() < two_tags.specificity());
        assert!(two_tags.specificity() < one_class.specificity());
        assert!(one_class.specificity() < two_classes_one_tag.specificity());
        assert!(two_classes_one_tag.specificity() < one_id.specificity());
    }

    #[test]
    fn matches_compound_selector_and_ignores_text_nodes() {
        let dom = DomTree::parse(r#"<div id="hero" class="active foo card">hello</div><p class="card-large"></p>"#);
        let div_id = find_by_tag(&dom, "div");
        let p_id = find_by_tag(&dom, "p");
        let text_id = dom.node(div_id).children[0];

        let target = CompoundSelector {
            tag: Some("div".into()),
            id: Some("hero".into()),
            classes: vec!["card".into(), "active".into()],
        };
        assert!(target.matches(&dom, div_id));
        assert!(!target.matches(&dom, p_id));
        assert!(!target.matches(&dom, text_id));

        let card_only = CompoundSelector {
            classes: vec!["card".into()],
            ..Default::default()
        };
        assert!(card_only.matches(&dom, div_id));
        assert!(!card_only.matches(&dom, p_id));

        let universal = CompoundSelector::default();
        assert!(universal.matches(&dom, div_id));
        assert!(!universal.matches(&dom, text_id));
    }

    #[test]
    fn matches_descendant_chain_without_reusing_same_ancestor() {
        let dom = DomTree::parse(
            r#"<div id="app"><section class="card"><p><span class="hl">hi</span></p></section></div>"#,
        );
        let span_id = find_by_tag(&dom, "span");

        let hit = Selector {
            parts: vec![
                CompoundSelector {
                    id: Some("app".into()),
                    ..Default::default()
                },
                CompoundSelector {
                    classes: vec!["card".into()],
                    ..Default::default()
                },
                CompoundSelector {
                    tag: Some("span".into()),
                    classes: vec!["hl".into()],
                    ..Default::default()
                },
            ],
        };
        assert!(hit.matches(&dom, span_id));

        let double_div = Selector {
            parts: vec![
                CompoundSelector {
                    tag: Some("div".into()),
                    ..Default::default()
                },
                CompoundSelector {
                    tag: Some("div".into()),
                    ..Default::default()
                },
                CompoundSelector {
                    tag: Some("span".into()),
                    ..Default::default()
                },
            ],
        };
        assert!(!double_div.matches(&dom, span_id));

        let empty = Selector { parts: Vec::new() };
        assert!(!empty.matches(&dom, span_id));
    }
}
