use std::collections::HashMap;

use crate::dom::{
    DomTree, NodeId,
    tokenizer::{StartTagData, Token},
};

const VOID_TAGS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

const HEAD_TAGS: &[&str] = &[
    "base", "basefont", "bgsound", "noscript", "link", "meta", "title", "style", "script",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InsertionMode {
    Initial,
    BeforeHead,
    InHead,
    AfterHead,
    InBody,
    AfterBody,
}

impl DomTree {
    pub fn parse(input: &str) -> Self {
        let mut builder = TreeBuilder::new();
        for token in Token::tokenize(input) {
            let mut pending = Some(token);
            while let Some(t) = pending {
                pending = builder.process(t)
            }
        }
        builder.finish()
    }
}

struct TreeBuilder {
    dom: DomTree,
    open_elements: Vec<NodeId>,
    mode: InsertionMode,
}

impl TreeBuilder {
    fn new() -> Self {
        Self {
            dom: DomTree::new(),
            open_elements: Vec::new(),
            mode: InsertionMode::Initial,
        }
    }
    fn process(&mut self, token: Token) -> Option<Token> {
        if matches!(token, Token::Comment(_)) {
            return None;
        }
        match self.mode {
            InsertionMode::Initial => self.process_initial(token),
            InsertionMode::BeforeHead => self.process_before_head(token),
            InsertionMode::InHead => self.process_in_head(token),
            InsertionMode::AfterHead => self.process_after_head(token),
            InsertionMode::InBody => self.process_in_body(token),
            InsertionMode::AfterBody => self.process_after_body(token),
        }
    }
    fn process_initial(&mut self, token: Token) -> Option<Token> {
        match token {
            Token::Text(ref text) if text.trim().is_empty() => None,
            Token::StartTag(tag) if tag.name == "html" => {
                self.insert_element(tag);
                self.mode = InsertionMode::BeforeHead;
                None
            }
            other => {
                self.insert_implicit("html");
                self.mode = InsertionMode::BeforeHead;
                Some(other)
            }
        }
    }
    fn process_before_head(&mut self, token: Token) -> Option<Token> {
        match token {
            Token::Text(ref text) if text.trim().is_empty() => None,
            Token::StartTag(tag) if tag.name == "head" => {
                let self_closing = tag.self_closing;
                self.insert_element(tag);
                self.mode = if self_closing {
                    InsertionMode::AfterHead
                } else {
                    InsertionMode::InHead
                };
                None
            }
            Token::StartTag(ref tag) if HEAD_TAGS.contains(&tag.name.as_str()) => {
                self.insert_implicit("head");
                self.mode = InsertionMode::InHead;
                Some(token)
            }
            other => {
                self.mode = InsertionMode::AfterHead;
                Some(other)
            }
        }
    }
    fn process_in_head(&mut self, token: Token) -> Option<Token> {
        if self.current_tag() != Some("head") {
            match token {
                Token::Text(text) => self.insert_text(text),
                Token::EndTag(name) => {
                    self.close_element(&name);
                    if name == "head" {
                        self.mode = InsertionMode::AfterHead;
                    }
                }
                Token::StartTag(tag) => self.insert_element(tag),
                Token::Comment(_) => unreachable!(),
            }
            return None;
        }
        match token {
            Token::Text(ref text) if text.trim().is_empty() => None,
            Token::StartTag(tag) if HEAD_TAGS.contains(&tag.name.as_str()) => {
                self.insert_element(tag);
                None
            }
            Token::EndTag(ref name) if name == "head" => {
                self.open_elements.pop();
                self.mode = InsertionMode::AfterHead;
                None
            }
            other => {
                self.open_elements.pop();
                self.mode = InsertionMode::AfterHead;
                Some(other)
            }
        }
    }
    fn process_after_head(&mut self, token: Token) -> Option<Token> {
        match token {
            Token::Text(ref text) if text.trim().is_empty() => None,
            Token::StartTag(tag) if tag.name == "body" => {
                self.insert_element(tag);
                self.mode = InsertionMode::InBody;
                None
            }
            Token::EndTag(ref name) if name == "html" => None,
            other => {
                self.insert_implicit("body");
                self.mode = InsertionMode::InBody;
                Some(other)
            }
        }
    }
    fn process_in_body(&mut self, token: Token) -> Option<Token> {
        match token {
            Token::Text(text) => self.insert_text(text),
            Token::StartTag(tag) => {
                if matches!(
                    (self.current_tag(), tag.name.as_str()),
                    (Some("p"), "p") | (Some("li"), "li")
                ) {
                    self.open_elements.pop();
                }
                self.insert_element(tag);
            }
            Token::EndTag(ref name) if name == "body" => {
                if let Some(pos) = self.open_elements.iter().rposition(|&id| {
                    self.dom
                        .node(id)
                        .as_element()
                        .is_some_and(|el_data| el_data.tag == "body")
                }) {
                    self.open_elements.truncate(pos + 1);
                }
                self.mode = InsertionMode::AfterBody
            }
            Token::EndTag(name) => self.close_element(&name),
            Token::Comment(_) => unreachable!(),
        }
        None
    }
    fn process_after_body(&mut self, token: Token) -> Option<Token> {
        match token {
            Token::Text(ref text) if text.trim().is_empty() => None,
            Token::EndTag(name) if name == "html" => None,
            other => {
                self.mode = InsertionMode::InBody;
                Some(other)
            }
        }
    }
    fn finish(mut self) -> DomTree {
        if self.dom.is_empty() {
            self.insert_implicit("html");
            self.insert_implicit("body");
        }
        self.dom
    }

    fn current_tag(&self) -> Option<&str> {
        let &top = self.open_elements.last()?;
        self.dom.node(top).as_element().map(|e| e.tag.as_str())
    }
    fn insert_text(&mut self, text: String) {
        let parent = self.open_elements.last().copied();
        self.dom.add_text(text, parent);
    }
    fn insert_element(&mut self, tag: StartTagData) {
        let is_void = tag.self_closing || VOID_TAGS.contains(&tag.name.as_str());
        let parent = self.open_elements.last().copied();
        let id = self.dom.add_element(tag.name, tag.attributes, parent);
        if !is_void {
            self.open_elements.push(id);
        }
    }
    fn insert_implicit(&mut self, name: &str) {
        self.insert_element(StartTagData {
            name: name.into(),
            attributes: HashMap::new(),
            self_closing: false,
        });
    }
    fn close_element(&mut self, name: &str) {
        let pos = self
            .open_elements
            .iter()
            .rposition(|&id| {
                self.dom
                    .node(id)
                    .as_element()
                    .is_some_and(|e| e.tag == name)
            })
            .filter(|&idx| idx > 0);
        if let Some(pos) = pos {
            self.open_elements.truncate(pos)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::NodeKind;

    fn dump_node(dom: &DomTree, id: NodeId) -> String {
        match &dom.node(id).kind {
            NodeKind::Text(text) => format!("{text:?}"),
            NodeKind::Element(el) => {
                let children: String = dom
                    .node(id)
                    .children
                    .iter()
                    .map(|&child| dump_node(dom, child))
                    .collect();
                format!("<{}>{}</{}>", el.tag, children, el.tag)
            }
        }
    }

    fn dump(html: &str) -> String {
        let dom = DomTree::parse(html);
        let root = dom.root().expect("parsed DOM should have a root node");
        dump_node(&dom, root)
    }

    #[test]
    fn fills_implicit_html_head_and_body() {
        assert_eq!(dump(""), "<html><body></body></html>");
        assert_eq!(dump("<!-- only comment -->"), "<html><body></body></html>");
        assert_eq!(dump("<p>hi</p>"), "<html><body><p>\"hi\"</p></body></html>");
        assert_eq!(
            dump("<title>T</title><p>hi</p>"),
            "<html><head><title>\"T\"</title></head><body><p>\"hi\"</p></body></html>"
        );
    }

    #[test]
    fn ignores_whitespace_around_document_and_head() {
        let html = "<html>\n  <head>\n    <meta charset=utf-8>\n    <title>Page</title>\n  </head>\n  <body><p>hi</p></body>\n</html>";
        assert_eq!(
            dump(html),
            "<html><head><meta></meta><title>\"Page\"</title></head><body><p>\"hi\"</p></body></html>"
        );
        assert_eq!(
            dump("<html><head><title>T</title></head></html>"),
            "<html><head><title>\"T\"</title></head></html>"
        );
    }

    #[test]
    fn keeps_void_and_self_closing_tags_out_of_open_stack() {
        assert_eq!(
            dump("<p>a<br>b<img src=/a.png/><input disabled></p>"),
            "<html><body><p>\"a\"<br></br>\"b\"<img></img><input></input></p></body></html>"
        );
    }

    #[test]
    fn auto_closes_p_and_li_while_preserving_nested_lists() {
        assert_eq!(
            dump("<p>one<p>two"),
            "<html><body><p>\"one\"</p><p>\"two\"</p></body></html>"
        );
        assert_eq!(
            dump("<ul><li>a<li>b<ul><li>c</ul></ul>"),
            "<html><body><ul><li>\"a\"</li><li>\"b\"<ul><li>\"c\"</li></ul></li></ul></body></html>"
        );
    }

    #[test]
    fn recovers_from_mismatched_and_stray_end_tags() {
        assert_eq!(
            dump("<p><b>hi</p><p>next</p>"),
            "<html><body><p><b>\"hi\"</b></p><p>\"next\"</p></body></html>"
        );
        assert_eq!(
            dump("<p>hi</div></p></html>"),
            "<html><body><p>\"hi\"</p></body></html>"
        );
        assert_eq!(
            dump("<head><title>T</head><p>hi</p>"),
            "<html><head><title>\"T\"</title></head><body><p>\"hi\"</p></body></html>"
        );
        assert_eq!(
            dump("<body><p>1</body><p>2</p></html>"),
            "<html><body><p>\"1\"</p><p>\"2\"</p></body></html>"
        );
    }

    #[test]
    fn parses_body_script_with_unquoted_path_and_ignores_comments() {
        let html = "<!-- note --><p>hi</p><script src=/comment.js>if (a < b) {}</script>";
        let dom = DomTree::parse(html);
        assert_eq!(
            dump_node(&dom, dom.root().unwrap()),
            "<html><body><p>\"hi\"</p><script>\"if (a < b) {}\"</script></body></html>"
        );

        let script_id = dom
            .preorder()
            .into_iter()
            .find(|&id| dom.node(id).as_element().is_some_and(|e| e.tag == "script"))
            .expect("script element should exist");
        let attrs = &dom.node(script_id).as_element().unwrap().attributes;
        assert_eq!(attrs.get("src").map(String::as_str), Some("/comment.js"));
    }
}
