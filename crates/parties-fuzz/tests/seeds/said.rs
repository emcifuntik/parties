//! What people write to each other, as the client and the server read it for
//! more than its words.

use super::{Seeds, text};

pub fn all() -> [(&'static str, Seeds); 2] {
    [
        ("chat_search", searches()),
        ("message_links", message_links()),
    ]
}

fn searches() -> Seeds {
    text(&[
        "message another",
        "say \"hi\" OR NOT c*",
        "text:a NEAR(b c)",
        "a.a.a.a",
        "Zażółć gęślą",
    ])
}

fn message_links() -> Seeds {
    text(&[
        "https://example.org/?id=1&host=https%3A%2F%2Fexample.org%2Fserver",
        "(see HTTP://user@[::1]:80/a_(b)), and <https://a.b/c[1]>.",
        "https://ru.wikipedia.org/wiki/\u{420}\u{443}\u{441}\u{44c}\u{bb}",
        "http:// xhttps://a.b file:///c:/x.exe",
        "https://a.b/\u{202e}gpj.exe\nhttps://c.d",
    ])
}
