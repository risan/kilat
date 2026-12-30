//! A small JSON reader for tsconfig.json, composer.json and package.json. It allows comments and
//! trailing commas, and gives up quietly on broken files.

use std::str::Chars;

#[derive(Debug, PartialEq)]
pub enum Json {
    Object(Vec<(String, Json)>),
    Array(Vec<Json>),
    String(String),
    /// Numbers, true, false and null: nobody here asks for them.
    Other,
}

const MAX_DEPTH: usize = 50;

impl Json {
    pub fn parse(text: &str) -> Option<Json> {
        let mut parser = Parser {
            rest: text.trim_start_matches('\u{feff}').chars(),
        };
        parser.value(0)
    }

    pub fn get(&self, key: &str) -> Option<&Json> {
        self.entries()
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    }

    pub fn entries(&self) -> &[(String, Json)] {
        match self {
            Json::Object(entries) => entries,
            _ => &[],
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::String(text) => Some(text),
            _ => None,
        }
    }

    /// The strings in an array, or the string itself.
    pub fn strings(&self) -> Vec<&str> {
        match self {
            Json::Array(items) => items.iter().filter_map(Json::as_str).collect(),
            _ => self.as_str().into_iter().collect(),
        }
    }
}

struct Parser<'a> {
    rest: Chars<'a>,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.rest.clone().next()
    }

    fn skip_space(&mut self) {
        loop {
            let text = self.rest.as_str().trim_start();

            let after = if text.starts_with("//") {
                text.find('\n').map_or("", |at| &text[at..])
            } else if text.starts_with("/*") {
                text.find("*/").map_or("", |at| &text[at + 2..])
            } else {
                self.rest = text.chars();
                return;
            };
            self.rest = after.chars();
        }
    }

    fn value(&mut self, depth: usize) -> Option<Json> {
        self.skip_space();

        if depth > MAX_DEPTH {
            return None;
        }

        match self.peek()? {
            '{' => self.object(depth),
            '[' => self.array(depth),
            '"' => self.string().map(Json::String),
            _ => {
                let text = self.rest.as_str();
                let end = text.find([',', '}', ']', '\n', ' ']).unwrap_or(text.len());
                self.rest = text[end..].chars();
                (end > 0).then_some(Json::Other)
            }
        }
    }

    fn object(&mut self, depth: usize) -> Option<Json> {
        let mut entries = Vec::new();
        self.rest.next();

        loop {
            self.skip_space();

            match self.peek()? {
                '}' => {
                    self.rest.next();
                    return Some(Json::Object(entries));
                }
                ',' => {
                    self.rest.next();
                }
                _ => {
                    let key = self.string()?;
                    self.skip_space();

                    if self.rest.next() != Some(':') {
                        return None;
                    }

                    entries.push((key, self.value(depth + 1)?));
                }
            }
        }
    }

    fn array(&mut self, depth: usize) -> Option<Json> {
        let mut items = Vec::new();
        self.rest.next();

        loop {
            self.skip_space();

            match self.peek()? {
                ']' => {
                    self.rest.next();
                    return Some(Json::Array(items));
                }
                ',' => {
                    self.rest.next();
                }
                _ => items.push(self.value(depth + 1)?),
            }
        }
    }

    fn string(&mut self) -> Option<String> {
        let mut text = String::new();

        if self.rest.next() != Some('"') {
            return None;
        }

        loop {
            match self.rest.next()? {
                '"' => return Some(text),
                '\\' => match self.rest.next()? {
                    'n' => text.push('\n'),
                    't' => text.push('\t'),
                    'u' => {
                        let code: String = self.rest.by_ref().take(4).collect();
                        let code = u32::from_str_radix(&code, 16).ok()?;
                        text.push(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER));
                    }
                    other => text.push(other),
                },
                other => text.push(other),
            }
        }
    }
}
