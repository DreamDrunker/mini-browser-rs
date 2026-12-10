use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartTagData {
    pub name: String,
    pub attributes: HashMap<String, String>,
    pub self_closing: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Token {
    StartTag(StartTagData),
    EndTag(String),
    Text(String),
    Comment(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Data,
    ScriptData,
}

struct Step<'a> {
    token: Option<Token>,
    rest: &'a str,
    next_state: State,
}
impl Token {
    pub fn tokenize(input: &str) -> Vec<Token> {
        std::iter::successors(Self::next_step(input, State::Data), |step| {
            Self::next_step(step.rest, step.next_state)
        })
        .filter_map(|step| step.token)
        .collect()
    }

    fn next_step(rest: &str, state: State) -> Option<Step<'_>> {
        if rest.is_empty() {
            return None;
        }
        let step = match state {
            State::Data => Self::read_data(rest),
            State::ScriptData => Self::read_script_data(rest),
        };
        Some(step)
    }

    fn read_script_data(rest: &str) -> Step<'_> {
        let lower = rest.to_ascii_lowercase();
        match lower.find("</script>") {
            Some(end_idx) => {
                let (script_text, after) = rest.split_at(end_idx);
                let token = (!script_text.is_empty()).then(|| Self::Text(script_text.into()));
                Step {
                    token,
                    rest: after,
                    next_state: State::Data,
                }
            }
            None => Step {
                token: Some(Token::Text(rest.into())),
                rest: "",
                next_state: State::Data,
            },
        }
    }

    fn read_data(rest: &str) -> Step<'_> {
        if let Some(after_open) = rest.strip_prefix("<!--") {
            return Self::read_comment(after_open);
        }
        if let Some(after_lt) = rest.strip_prefix("<") {
            return Self::read_tag(after_lt);
        }
        let end = rest.find("<").unwrap_or(rest.len());
        let (raw_text, after) = rest.split_at(end);
        Step {
            token: Some(Self::Text(Self::decode_entities(raw_text))),
            rest: after,
            next_state: State::Data,
        }
    }

    fn read_comment(after_open: &str) -> Step<'_> {
        match after_open.find("-->") {
            Some(end_idx) => Step {
                token: Some(Self::Comment(after_open[..end_idx].into())),
                rest: &after_open[end_idx + 3..],
                next_state: State::Data,
            },
            None => Step {
                token: Some(Self::Comment(after_open.into())),
                rest: "",
                next_state: State::Data,
            },
        }
    }

    fn read_tag(after_lt: &str) -> Step<'_> {
        let mut cursor = Cursor::new(after_lt);
        cursor.skip_whitespace();
        if cursor.eat("!") {
            cursor.take_while(|c| c != '>');
            cursor.eat(">");
            return Step {
                token: None,
                rest: cursor.rest,
                next_state: State::Data,
            };
        }
        if cursor.eat("/") {
            let name = cursor.take_while(|c| c != '>').trim().to_ascii_lowercase();
            cursor.eat(">");
            return Step {
                token: (!name.is_empty()).then_some(Self::EndTag(name)),
                rest: cursor.rest,
                next_state: State::Data,
            };
        }
        let name = cursor
            .take_while(|c| !c.is_whitespace() && c != '/' && c != '>')
            .to_ascii_lowercase();
        let mut attributes = HashMap::new();
        while let Some((key, value)) = Self::parse_attr(&mut cursor) {
            attributes.insert(key, value);
        }
        cursor.skip_whitespace();
        let self_closing = cursor.eat("/");
        cursor.take_while(|c| c != '>');
        cursor.eat(">");
        let next_state = if name == "script" && !self_closing {
            State::ScriptData
        } else {
            State::Data
        };
        Step {
            token: (!name.is_empty()).then_some(Self::StartTag(StartTagData {
                name,
                attributes,
                self_closing,
            })),
            rest: cursor.rest,
            next_state,
        }
    }

    fn parse_attr(cursor: &mut Cursor<'_>) -> Option<(String, String)> {
        cursor.skip_whitespace();
        let key = cursor
            .take_while(|c| c != '=' && !c.is_whitespace() && c != '/' && c != '>')
            .to_ascii_lowercase();
        if key.is_empty() {
            return None;
        }
        cursor.skip_whitespace();
        if !cursor.eat("=") {
            return Some((key, String::new()));
        }
        cursor.skip_whitespace();
        let value = cursor
            .take_quoted()
            .unwrap_or_else(|| cursor.take_while(|c| !c.is_whitespace() && c != '>'));
        Some((key, Self::decode_entities(value)))
    }
    fn decode_entities(s: &str) -> String {
        s.replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#39;", "'")
            .replace("&apos;", "'")
            .replace("&amp;", "&")
    }
}

struct Cursor<'a> {
    rest: &'a str,
}

impl<'a> Cursor<'a> {
    fn new(input: &'a str) -> Self {
        Self { rest: input }
    }
    fn skip_whitespace(&mut self) {
        self.rest = self.rest.trim_start();
    }
    fn eat(&mut self, prefix: &str) -> bool {
        let Some(after) = self.rest.strip_prefix(prefix) else {
            return false;
        };
        self.rest = after;
        true
    }
    fn take_to(&mut self, end: usize) -> &'a str {
        let (taken, after) = self.rest.split_at(end);
        self.rest = after;
        taken
    }
    fn take_while(&mut self, mut pred: impl FnMut(char) -> bool) -> &'a str {
        let end = self.rest.find(|c| !pred(c)).unwrap_or(self.rest.len());
        let (taken, after) = self.rest.split_at(end);
        self.rest = after;
        taken
    }
    fn take_quoted(&mut self) -> Option<&'a str> {
        let quote = if self.eat("\"") {
            "\""
        } else if self.eat("'") {
            "'"
        } else {
            return None;
        };
        let end = self.rest.find(quote).unwrap_or(self.rest.len());
        let value = self.take_to(end);
        self.eat(quote);
        Some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizes_tags_text_and_skips_doctype() {
        let tokens = Token::tokenize("<!doctype html><P>Hello</P>");
        assert_eq!(
            tokens,
            vec![
                Token::StartTag(StartTagData {
                    name: "p".into(),
                    attributes: HashMap::new(),
                    self_closing: false,
                }),
                Token::Text("Hello".into()),
                Token::EndTag("p".into()),
            ]
        );
    }

    #[test]
    fn parses_quoted_unquoted_boolean_and_gt_inside_attrs() {
        let tokens = Token::tokenize(r#"<div title="a > b" data-x='1 2' id=main disabled /><br/>"#);
        assert_eq!(
            tokens,
            vec![
                Token::StartTag(StartTagData {
                    name: "div".into(),
                    attributes: HashMap::from([
                        ("title".into(), "a > b".into()),
                        ("data-x".into(), "1 2".into()),
                        ("id".into(), "main".into()),
                        ("disabled".into(), String::new()),
                    ]),
                    self_closing: true,
                }),
                Token::StartTag(StartTagData {
                    name: "br".into(),
                    attributes: HashMap::new(),
                    self_closing: true,
                }),
            ]
        );
    }

    #[test]
    fn preserves_raw_script_text_and_handles_comments() {
        let html = "<!-- hi --><script>if (a < b && c > d) {}</script><!-- unclosed";
        let tokens = Token::tokenize(html);
        assert_eq!(
            tokens,
            vec![
                Token::Comment(" hi ".into()),
                Token::StartTag(StartTagData {
                    name: "script".into(),
                    attributes: HashMap::new(),
                    self_closing: false,
                }),
                Token::Text("if (a < b && c > d) {}".into()),
                Token::EndTag("script".into()),
                Token::Comment(" unclosed".into()),
            ]
        );
    }

    #[test]
    fn decodes_html_entities_without_double_decoding() {
        let tokens = Token::tokenize("<p>&lt;script&gt; &amp;lt; &quot;hi&quot;</p>");
        assert_eq!(tokens[1], Token::Text("<script> &lt; \"hi\"".into()));
    }
}
