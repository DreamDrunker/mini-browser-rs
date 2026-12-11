use std::iter::successors;

#[derive(Clone, Debug, PartialEq)]
pub enum CssToken {
    Ident(String),
    Hash(String),
    Number(f32),
    Percentage(f32),
    Dimension(f32, String),
    Str(String),
    Whitespace,
    Colon,
    Semicolon,
    Comma,
    LBrace,
    RBrace,
    LParen,
    RParen,
    Delim(char),
}

struct Step<'a> {
    token: Option<CssToken>,
    rest: &'a str,
}
impl<'a> Step<'a> {
    fn emit(token: CssToken, rest: &'a str) -> Self {
        Self {
            token: Some(token),
            rest,
        }
    }
    fn skip(rest: &'a str) -> Self {
        Self { token: None, rest }
    }
}

impl CssToken {
    pub fn tokenize(input: &str) -> Vec<CssToken> {
        successors(Self::next_step(input), |step| Self::next_step(step.rest))
            .filter_map(|step| step.token)
            .collect()
    }
    fn next_step(rest: &str) -> Option<Step<'_>> {
        let mut chars = rest.chars();
        let (c0, c1, c2) = (chars.next()?, chars.next(), chars.next());
        let step = match (c0, c1, c2) {
            ('/', Some('*'), _) => Step::skip(rest[2..].find("*/").map_or("", |i| &rest[i + 4..])),
            (c, _, _) if c.is_whitespace() => Step::emit(Self::Whitespace, rest.trim_start()),
            ('"' | '\'', _, _) => Self::read_string(&rest[1..], c0),
            ('#', _, _) => Self::read_hash(&rest[1..]),
            _ if starts_number(c0, c1, c2) => Self::read_number(rest),
            _ if starts_ident(c0, c1) => Self::read_ident(rest),
            (':', _, _) => Step::emit(Self::Colon, &rest[1..]),
            (';', _, _) => Step::emit(Self::Semicolon, &rest[1..]),
            (',', _, _) => Step::emit(Self::Comma, &rest[1..]),
            ('{', _, _) => Step::emit(Self::LBrace, &rest[1..]),
            ('}', _, _) => Step::emit(Self::RBrace, &rest[1..]),
            ('(', _, _) => Step::emit(Self::LParen, &rest[1..]),
            (')', _, _) => Step::emit(Self::RParen, &rest[1..]),
            (other, _, _) => Step::emit(Self::Delim(other), &rest[other.len_utf8()..]),
        };
        Some(step)
    }
    fn read_string(rest: &str, ch: char) -> Step<'_> {
        let (text, rest) = rest
            .find(ch)
            .map_or((rest, ""), |i| (&rest[..i], &rest[i + 1..]));
        Step::emit(Self::Str(text.into()), rest)
    }
    fn read_hash(rest: &str) -> Step<'_> {
        let (name, rest) = rest.split_at(
            rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
                .map_or(rest.len(), |pos| pos),
        );
        let token = if name.is_empty() {
            Self::Delim('#')
        } else {
            Self::Hash(name.into())
        };
        Step::emit(token, rest)
    }
    fn read_number(rest: &str) -> Step<'_> {
        let after_int = rest
            .strip_prefix(['+', '-'])
            .map_or(rest, |rest| rest)
            .trim_start_matches(|c: char| c.is_ascii_digit());
        let after = after_int
            .strip_prefix('.')
            .filter(|s| s.starts_with(|c: char| c.is_ascii_digit()))
            .map_or(after_int, |s| {
                s.trim_start_matches(|c: char| c.is_ascii_digit())
            });
        let value = rest[..rest.len() - after.len()]
            .parse::<f32>()
            .map_or(0.0, |f| f);
        let mut suffix = after.chars();
        match (suffix.next(), suffix.next()) {
            (Some('%'), _) => Step::emit(Self::Percentage(value), &after[1..]),
            (Some(c0), c1) if starts_ident(c0, c1) => {
                let (unit, next) = after.split_at(
                    after
                        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
                        .map_or(after.len(), |pos| pos),
                );
                Step::emit(Self::Dimension(value, unit.to_ascii_lowercase()), next)
            }
            _ => Step::emit(Self::Number(value), after),
        }
    }

    fn read_ident(rest: &str) -> Step<'_> {
        let (ident, next) = rest.split_at(
            rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
                .map_or(rest.len(), |pos| pos),
        );
        Step::emit(Self::Ident(ident.into()), next)
    }
}

fn starts_number(c0: char, c1: Option<char>, c2: Option<char>) -> bool {
    match (c0, c1, c2) {
        (c, _, _) if c.is_ascii_digit() => true,
        ('+' | '-', Some(c), _) if c.is_ascii_digit() => true,
        ('+' | '-', Some('.'), Some(c)) if c.is_ascii_digit() => true,
        ('.', Some(c), _) if c.is_ascii_digit() => true,
        _ => false,
    }
}
fn starts_ident(c0: char, c1: Option<char>) -> bool {
    c0.is_ascii_alphabetic()
        || c0 == '_'
        || (c0 == '-' && c1.is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizes_selectors_with_whitespace_and_comments() {
        let tokens = CssToken::tokenize("div.card/*hi*/ #Main h1");
        assert_eq!(
            tokens,
            vec![
                CssToken::Ident("div".into()),
                CssToken::Delim('.'),
                CssToken::Ident("card".into()),
                CssToken::Whitespace,
                CssToken::Hash("Main".into()),
                CssToken::Whitespace,
                CssToken::Ident("h1".into()),
            ]
        );
    }

    #[test]
    fn distinguishes_numbers_dimensions_percentages_and_idents() {
        let tokens = CssToken::tokenize("16px -10.5px -.5EM .5s 80% 0 -webkit-box --var .card 10.card");
        assert_eq!(
            tokens,
            vec![
                CssToken::Dimension(16.0, "px".into()),
                CssToken::Whitespace,
                CssToken::Dimension(-10.5, "px".into()),
                CssToken::Whitespace,
                CssToken::Dimension(-0.5, "em".into()),
                CssToken::Whitespace,
                CssToken::Dimension(0.5, "s".into()),
                CssToken::Whitespace,
                CssToken::Percentage(80.0),
                CssToken::Whitespace,
                CssToken::Number(0.0),
                CssToken::Whitespace,
                CssToken::Ident("-webkit-box".into()),
                CssToken::Whitespace,
                CssToken::Ident("--var".into()),
                CssToken::Whitespace,
                CssToken::Delim('.'),
                CssToken::Ident("card".into()),
                CssToken::Whitespace,
                CssToken::Number(10.0),
                CssToken::Delim('.'),
                CssToken::Ident("card".into()),
            ]
        );
    }

    #[test]
    fn tokenizes_declarations_strings_and_functions() {
        let tokens =
            CssToken::tokenize(r#"body { font-family: "PingFang SC", 'Arial'; transform: translate(10px, -20px); color: #ff00aa }"#);
        assert_eq!(
            tokens,
            vec![
                CssToken::Ident("body".into()),
                CssToken::Whitespace,
                CssToken::LBrace,
                CssToken::Whitespace,
                CssToken::Ident("font-family".into()),
                CssToken::Colon,
                CssToken::Whitespace,
                CssToken::Str("PingFang SC".into()),
                CssToken::Comma,
                CssToken::Whitespace,
                CssToken::Str("Arial".into()),
                CssToken::Semicolon,
                CssToken::Whitespace,
                CssToken::Ident("transform".into()),
                CssToken::Colon,
                CssToken::Whitespace,
                CssToken::Ident("translate".into()),
                CssToken::LParen,
                CssToken::Dimension(10.0, "px".into()),
                CssToken::Comma,
                CssToken::Whitespace,
                CssToken::Dimension(-20.0, "px".into()),
                CssToken::RParen,
                CssToken::Semicolon,
                CssToken::Whitespace,
                CssToken::Ident("color".into()),
                CssToken::Colon,
                CssToken::Whitespace,
                CssToken::Hash("ff00aa".into()),
                CssToken::Whitespace,
                CssToken::RBrace,
            ]
        );
    }

    #[test]
    fn handles_unclosed_tokens_bare_hash_eof_ident_and_utf8() {
        assert_eq!(
            CssToken::tokenize("color: red"),
            vec![
                CssToken::Ident("color".into()),
                CssToken::Colon,
                CssToken::Whitespace,
                CssToken::Ident("red".into()),
            ]
        );
        assert_eq!(
            CssToken::tokenize("div/* unclosed"),
            vec![CssToken::Ident("div".into())]
        );
        assert_eq!(
            CssToken::tokenize("# 中 'abc"),
            vec![
                CssToken::Delim('#'),
                CssToken::Whitespace,
                CssToken::Delim('中'),
                CssToken::Whitespace,
                CssToken::Str("abc".into()),
            ]
        );
    }
}
