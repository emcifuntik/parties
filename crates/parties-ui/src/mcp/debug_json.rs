//! From the `Debug` text of a value to JSON.
//!
//! The state of the window is plain data that derives `Debug` and nothing
//! else: it has no serialisation of its own, and a test still has to read
//! it. Rather than a second description of every type, which would have to
//! follow each change of the model by hand, the tool reads what `Debug`
//! prints. The grammar of a derived `Debug` is small and regular:
//!
//! | `Debug` prints | JSON |
//! |---|---|
//! | `Name { a: 1, b: "x" }` | `{"_type": "Name", "a": 1, "b": "x"}` |
//! | `Name(1, 2)` | `{"Name": [1, 2]}` |
//! | `Name(x)` | `{"Name": x}`; `x` alone for `Some` and for a name that ends in `Id` |
//! | `Name` | `"Name"`; `null` for `None` |
//! | `[a, b]`, `(a, b)`, `{a, b}` | `[a, b]` |
//! | `{k: v}` | `{"k": v}` |
//! | `"text"`, `'c'` | `"text"`, `"c"` |
//! | `12`, `-1.5`, `true` | `12`, `-1.5`, `true` |
//! | anything else (`1.5s`, `..`) | the text, as a string |
//!
//! A text that is not of this grammar is never an error: what cannot be
//! read as a value is kept as a string, so a hand-written `Debug` costs
//! detail and nothing else.

use serde_json::{Map, Number, Value};

/// The deepest a value is followed; below it the text is kept as it is.
const MAX_DEPTH: usize = 64;

/// The JSON of what `Debug` printed for a value.
#[must_use]
pub fn debug_to_json(text: &str) -> Value {
    let mut parser = Parser {
        chars: text.char_indices().peekable(),
        text,
        depth: 0,
    };
    let value = parser.value();
    parser.skip_space();
    if parser.chars.peek().is_some() {
        // Not all of it was understood: the text says more than the value.
        return Value::String(text.to_owned());
    }
    value
}

struct Parser<'a> {
    chars: std::iter::Peekable<std::str::CharIndices<'a>>,
    text: &'a str,
    depth: usize,
}

impl Parser<'_> {
    fn peek(&mut self) -> Option<char> {
        self.chars.peek().map(|(_, character)| *character)
    }

    fn position(&mut self) -> usize {
        self.chars
            .peek()
            .map_or(self.text.len(), |(index, _)| *index)
    }

    fn skip_space(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.chars.next();
        }
    }

    fn eat(&mut self, expected: char) -> bool {
        self.skip_space();
        if self.peek() == Some(expected) {
            self.chars.next();
            true
        } else {
            false
        }
    }

    fn value(&mut self) -> Value {
        self.skip_space();
        if self.depth >= MAX_DEPTH {
            return Value::String(self.raw());
        }
        self.depth += 1;
        let value = match self.peek() {
            Some('"') => Value::String(self.string('"')),
            Some('\'') => Value::String(self.string('\'')),
            Some('[') => {
                self.chars.next();
                Value::Array(self.sequence(']'))
            }
            Some('(') => {
                self.chars.next();
                Value::Array(self.sequence(')'))
            }
            Some('{') => {
                self.chars.next();
                self.braces()
            }
            Some(character) if character.is_alphabetic() || character == '_' => self.named(),
            _ => self.scalar(),
        };
        self.depth -= 1;
        value
    }

    /// A quoted text with Rust's escapes.
    fn string(&mut self, quote: char) -> String {
        self.chars.next();
        let mut out = String::new();
        while let Some((_, character)) = self.chars.next() {
            match character {
                '\\' => match self.chars.next().map(|(_, escaped)| escaped) {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('0') => out.push('\0'),
                    Some('u') => {
                        let mut code = String::new();
                        if self.peek() == Some('{') {
                            self.chars.next();
                            for (_, digit) in self.chars.by_ref() {
                                if digit == '}' {
                                    break;
                                }
                                code.push(digit);
                            }
                        }
                        let character = u32::from_str_radix(&code, 16)
                            .ok()
                            .and_then(char::from_u32)
                            .unwrap_or(char::REPLACEMENT_CHARACTER);
                        out.push(character);
                    }
                    Some(other) => out.push(other),
                    None => break,
                },
                character if character == quote => break,
                character => out.push(character),
            }
        }
        out
    }

    /// The values up to `close`, separated by commas.
    fn sequence(&mut self, close: char) -> Vec<Value> {
        let mut items = Vec::new();
        loop {
            self.skip_space();
            match self.peek() {
                None => break,
                Some(character) if character == close => {
                    self.chars.next();
                    break;
                }
                Some(',') => {
                    self.chars.next();
                    continue;
                }
                Some(_) => {}
            }
            let before = self.position();
            items.push(self.value());
            self.skip_space();
            match self.peek() {
                Some(',') => {
                    self.chars.next();
                }
                Some(character) if character == close => {
                    self.chars.next();
                    break;
                }
                None => break,
                Some(_) => {
                    // Something after a value that neither separates nor
                    // ends: kept as text. A step is always taken.
                    let rest = self.raw();
                    if !rest.is_empty() {
                        items.push(Value::String(rest));
                    }
                    if self.position() == before {
                        self.chars.next();
                    }
                }
            }
        }
        items
    }

    /// After `{`: a map (`k: v`) or a set (`a, b`).
    fn braces(&mut self) -> Value {
        let mut map = Map::new();
        let mut items = Vec::new();
        loop {
            if self.eat('}') {
                break;
            }
            if self.peek().is_none() {
                break;
            }
            let before = self.position();
            let key = self.value();
            if self.position() == before {
                // Nothing a value can start with: step over it.
                self.chars.next();
                continue;
            }
            if self.eat(':') {
                let value = self.value();
                let key = match key {
                    Value::String(text) => text,
                    other => other.to_string(),
                };
                map.insert(key, value);
            } else {
                items.push(key);
            }
            if !self.eat(',') {
                self.eat('}');
                break;
            }
        }
        if items.is_empty() {
            Value::Object(map)
        } else {
            if !map.is_empty() {
                items.push(Value::Object(map));
            }
            Value::Array(items)
        }
    }

    /// A name, and what follows it: fields, a tuple, or nothing.
    fn named(&mut self) -> Value {
        let start = self.position();
        while self
            .peek()
            .is_some_and(|character| character.is_alphanumeric() || character == '_')
        {
            self.chars.next();
        }
        // A path (`a::B`) is one name.
        loop {
            let position = self.position();
            if self.text[position..].starts_with("::") {
                self.chars.next();
                self.chars.next();
                while self
                    .peek()
                    .is_some_and(|character| character.is_alphanumeric() || character == '_')
                {
                    self.chars.next();
                }
            } else {
                break;
            }
        }
        let end = self.position();
        let name = &self.text[start..end];
        match name {
            "true" => return Value::Bool(true),
            "false" => return Value::Bool(false),
            "None" => return Value::Null,
            "NaN" | "inf" => return Value::String(name.to_owned()),
            _ => {}
        }
        self.skip_space();
        match self.peek() {
            Some('{') => {
                self.chars.next();
                let mut map = Map::new();
                map.insert("_type".to_owned(), Value::String(name.to_owned()));
                loop {
                    if self.eat('}') {
                        break;
                    }
                    if self.peek().is_none() {
                        break;
                    }
                    // `..` of a `finish_non_exhaustive`.
                    let position = self.position();
                    if self.text[position..].starts_with("..") {
                        self.chars.next();
                        self.chars.next();
                        map.insert("_more".to_owned(), Value::Bool(true));
                        self.eat(',');
                        continue;
                    }
                    let field_start = self.position();
                    while self
                        .peek()
                        .is_some_and(|character| character.is_alphanumeric() || character == '_')
                    {
                        self.chars.next();
                    }
                    let field_end = self.position();
                    let field = self.text[field_start..field_end].to_owned();
                    if field.is_empty() || !self.eat(':') {
                        // Not a field: give up on the rest of this value.
                        let rest = format!("{field} {}", self.raw());
                        map.insert("_rest".to_owned(), Value::String(rest.trim().to_owned()));
                        self.eat('}');
                        break;
                    }
                    let value = self.value();
                    map.insert(field, value);
                    if !self.eat(',') {
                        self.eat('}');
                        break;
                    }
                }
                Value::Object(map)
            }
            Some('(') => {
                self.chars.next();
                let mut items = self.sequence(')');
                let single = items.len() == 1;
                if single && (name == "Some" || name.ends_with("Id")) {
                    return items.remove(0);
                }
                let inner = if single {
                    items.remove(0)
                } else {
                    Value::Array(items)
                };
                let mut map = Map::new();
                map.insert(name.to_owned(), inner);
                Value::Object(map)
            }
            _ => Value::String(name.to_owned()),
        }
    }

    /// A number, or whatever stands where a value should: up to the next
    /// comma or closing bracket of this level.
    fn scalar(&mut self) -> Value {
        let raw = self.raw();
        if let Ok(integer) = raw.parse::<i64>() {
            return Value::Number(integer.into());
        }
        if let Ok(integer) = raw.parse::<u64>() {
            return Value::Number(integer.into());
        }
        if let Ok(float) = raw.parse::<f64>()
            && let Some(number) = Number::from_f64(float)
        {
            return Value::Number(number);
        }
        Value::String(raw)
    }

    /// The text up to the next comma, colon or closing bracket that is not
    /// inside brackets or quotes of its own.
    fn raw(&mut self) -> String {
        let start = self.position();
        let mut nesting = 0_usize;
        let mut quote: Option<char> = None;
        while let Some(character) = self.peek() {
            if let Some(open) = quote {
                self.chars.next();
                if character == '\\' {
                    self.chars.next();
                } else if character == open {
                    quote = None;
                }
                continue;
            }
            match character {
                '"' => quote = Some('"'),
                '(' | '[' | '{' => nesting += 1,
                ')' | ']' | '}' if nesting > 0 => nesting -= 1,
                ')' | ']' | '}' | ',' => break,
                _ => {}
            }
            self.chars.next();
        }
        let end = self.position();
        self.text[start..end].trim().to_owned()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::debug_to_json;

    #[derive(Debug)]
    #[allow(dead_code, reason = "read through Debug")]
    struct Id(u64);

    #[derive(Debug)]
    #[allow(dead_code, reason = "read through Debug")]
    struct UserId(u64);

    #[derive(Debug)]
    #[allow(dead_code, reason = "read through Debug")]
    enum View {
        Home,
        Party(UserId),
        Pair(u8, bool),
        Named { open: bool, title: String },
    }

    #[derive(Debug)]
    #[allow(dead_code, reason = "read through Debug")]
    struct State {
        view: View,
        other: View,
        pair: View,
        named: View,
        name: String,
        note: Option<String>,
        nothing: Option<u8>,
        rows: Vec<Id>,
        ratio: f32,
        offset: i32,
        place: (f32, f32),
        unit: (),
        letter: char,
        wait: std::time::Duration,
        map: std::collections::BTreeMap<String, u8>,
        set: std::collections::BTreeSet<u8>,
    }

    fn state() -> State {
        State {
            view: View::Home,
            other: View::Party(UserId(7)),
            pair: View::Pair(3, true),
            named: View::Named {
                open: true,
                title: "a \"quoted\" \u{43f}\u{440}\u{438}\u{432}\u{435}\u{442}, {x}".to_owned(),
            },
            name: "Mila\nRoss".to_owned(),
            note: Some("hi".to_owned()),
            nothing: None,
            rows: vec![Id(1), Id(2)],
            ratio: 0.5,
            offset: -4,
            place: (1.0, 2.5),
            unit: (),
            letter: 'x',
            wait: std::time::Duration::from_millis(1500),
            map: [("a".to_owned(), 1)].into(),
            set: [4, 5].into(),
        }
    }

    fn expected() -> serde_json::Value {
        json!({
            "_type": "State",
            "view": "Home",
            "other": {"Party": 7},
            "pair": {"Pair": [3, true]},
            "named": {
                "_type": "Named",
                "open": true,
                "title": "a \"quoted\" \u{43f}\u{440}\u{438}\u{432}\u{435}\u{442}, {x}",
            },
            "name": "Mila\nRoss",
            "note": "hi",
            "nothing": null,
            "rows": [1, 2],
            "ratio": 0.5,
            "offset": -4,
            "place": [1.0, 2.5],
            "unit": [],
            "letter": "x",
            "wait": "1.5s",
            "map": {"a": 1},
            "set": [4, 5],
        })
    }

    #[test]
    fn a_derived_debug_is_read_on_one_line_and_pretty() {
        let state = state();
        assert_eq!(debug_to_json(&format!("{state:?}")), expected());
        assert_eq!(debug_to_json(&format!("{state:#?}")), expected());
    }

    #[test]
    fn a_struct_that_hides_fields_says_so() {
        struct Hidden;
        impl std::fmt::Debug for Hidden {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.debug_struct("Hidden")
                    .field("shown", &1)
                    .finish_non_exhaustive()
            }
        }
        assert_eq!(
            debug_to_json(&format!("{Hidden:?}")),
            json!({"_type": "Hidden", "shown": 1, "_more": true})
        );
    }

    #[test]
    fn what_is_not_a_value_is_kept_as_text() {
        assert_eq!(debug_to_json("12 apples"), json!("12 apples"));
        assert_eq!(debug_to_json(""), json!(""));
        assert_eq!(
            debug_to_json("Name { broken"),
            json!({"_type": "Name", "_rest": "broken"})
        );
        // Nothing of this may loop or panic.
        for text in [
            "{",
            "[",
            "(",
            "Name(",
            "Name {",
            "\"open",
            "a::b::C(1",
            "{a: }",
            "[,,]",
        ] {
            let _ = debug_to_json(text);
        }
    }
}
