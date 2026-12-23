use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NodeId(pub usize);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElementData {
    pub tag: String,
    pub attributes: HashMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Text(String),
    Element(ElementData),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DomNode {
    pub id: NodeId,
    pub kind: NodeKind,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
}

impl DomNode {
    pub fn as_element(&self) -> Option<&ElementData> {
        match &self.kind {
            NodeKind::Text(_) => None,
            NodeKind::Element(data) => Some(data),
        }
    }
    pub fn as_element_mut(&mut self) -> Option<&mut ElementData> {
        match &mut self.kind {
            NodeKind::Text(_) => None,
            NodeKind::Element(data) => Some(data),
        }
    }
    pub fn as_text(&self) -> Option<&str> {
        match &self.kind {
            NodeKind::Text(text) => Some(text.as_str()),
            NodeKind::Element(_) => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DomTree {
    nodes: Vec<DomNode>,
    root: Option<NodeId>,
}

impl DomTree {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn root(&self) -> Option<NodeId> {
        self.root
    }
    pub fn node(&self, id: NodeId) -> &DomNode {
        &self.nodes[id.0]
    }
    pub fn node_mut(&mut self, id: NodeId) -> &mut DomNode {
        &mut self.nodes[id.0]
    }
    pub fn len(&self) -> usize {
        self.nodes.len()
    }
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
    pub fn push_node(&mut self, kind: NodeKind, parent: Option<NodeId>) -> NodeId {
        let id = NodeId(self.nodes.len());
        self.nodes.push(DomNode {
            id: id,
            kind: kind,
            parent: parent,
            children: Vec::new(),
        });
        match parent {
            Some(parent_id) => self.nodes[parent_id.0].children.push(id),
            None if self.root.is_none() => self.root = Some(id),
            None => {}
        }
        id
    }
    pub fn add_element(
        &mut self,
        tag: impl Into<String>,
        attributes: HashMap<String, String>,
        parent: Option<NodeId>,
    ) -> NodeId {
        let kind = NodeKind::Element(ElementData {
            tag: tag.into(),
            attributes,
        });
        self.push_node(kind, parent)
    }
    pub fn add_text(&mut self, text: impl Into<String>, parent: Option<NodeId>) -> NodeId {
        self.push_node(NodeKind::Text(text.into()), parent)
    }
    pub fn preorder(&self) -> Vec<NodeId> {
        let Some(root_id) = self.root else {
            return Vec::new();
        };
        let mut result = Vec::with_capacity(self.nodes.len());
        let mut stack = vec![root_id];
        while let Some(child_id) = stack.pop() {
            result.push(child_id);
            for &child_id in self.nodes[child_id.0].children.iter().rev() {
                stack.push(child_id)
            }
        }
        result
    }
    pub fn preorder_from(&self, start: NodeId) -> Vec<NodeId> {
        let mut result = Vec::new();
        let mut stack = vec![start];
        while let Some(id) = stack.pop() {
            result.push(id);
            for &child_id in self.nodes[id.0].children.iter().rev() {
                stack.push(child_id);
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_tree_has_no_root_and_empty_preorder() {
        let dom = DomTree::new();
        assert!(dom.is_empty());
        assert_eq!(dom.len(), 0);
        assert_eq!(dom.root(), None);
        assert!(dom.preorder().is_empty());
    }

    #[test]
    fn builds_arena_tree_and_traverses_in_preorder() {
        let mut dom = DomTree::new();
        let html = dom.add_element("html", HashMap::new(), None);
        let body = dom.add_element("body", HashMap::new(), Some(html));
        let p = dom.add_element("p", HashMap::new(), Some(body));
        let text = dom.add_text("hello", Some(p));
        let div = dom.add_element("div", HashMap::new(), Some(body));

        assert!(!dom.is_empty());
        assert_eq!(dom.root(), Some(html));
        assert_eq!(dom.len(), 5);
        assert_eq!(dom.node(body).parent, Some(html));
        assert_eq!(dom.node(body).children, vec![p, div]);
        assert_eq!(dom.node(p).as_element().map(|e| e.tag.as_str()), Some("p"));
        assert_eq!(dom.node(p).as_text(), None);
        assert_eq!(dom.node(text).as_text(), Some("hello"));
        assert_eq!(dom.node(text).as_element(), None);
        assert_eq!(dom.preorder(), vec![html, body, p, text, div]);
    }
}
