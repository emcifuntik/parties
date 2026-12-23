//! Draws the page for managing channels: one document, with nothing loaded
//! from elsewhere and nothing in it that is not escaped.

use core::fmt::{self, Display, Write as _};

use parties_update::release_files::package_name;
use parties_update::{Channel, parse_version};

use super::{Contents, Overview, Shown};
use crate::record::{ReleaseSummary, Summary};

const STYLE: &str = include_str!("page.css");
const SCRIPT: &str = include_str!("page.js");
/// The mark of the application, as the title bar of the client has it.
const MARK: &str = include_str!("../../../../packaging/icons/mark.svg");

/// From how many features on they can be filtered by name.
const FILTER_FROM: usize = 9;

/// What the page may do: run its own script, ask its own address, and
/// nothing else. No other page may show it in a frame.
pub(super) fn policy(nonce: &str) -> String {
    format!(
        "default-src 'none'; script-src 'nonce-{nonce}'; style-src 'nonce-{nonce}'; \
         connect-src 'self'; img-src data:; base-uri 'none'; form-action 'none'; \
         frame-ancestors 'none'"
    )
}

/// A text from anywhere, in an element or in an attribute with quotes.
struct Text<T>(T);

impl<T: Display> Display for Text<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for char in self.0.to_string().chars() {
            match char {
                '&' => f.write_str("&amp;")?,
                '<' => f.write_str("&lt;")?,
                '>' => f.write_str("&gt;")?,
                '"' => f.write_str("&quot;")?,
                '\'' => f.write_str("&#39;")?,
                other => f.write_char(other)?,
            }
        }
        Ok(())
    }
}

/// The document. `repository` is where the commits are, or empty.
pub(super) fn draw(overview: &Overview, repository: &str, nonce: &str) -> String {
    let rows = |shown: &[Shown]| -> String {
        let rows = shown.iter().map(|shown| row(shown, repository));
        rows.collect()
    };
    let everybody = rows(&overview.everybody);
    let features = if overview.features.is_empty() {
        "<div class=\"well\"><p>No features</p>\
         <p class=\"muted\">A release into a channel of its own appears here.</p></div>"
            .to_owned()
    } else {
        let rows = rows(&overview.features);
        format!(
            "<ul id=\"features\">{rows}</ul>\
             <p id=\"none\" class=\"muted\" hidden>No feature has that name.</p>"
        )
    };
    let filter = if overview.features.len() < FILTER_FROM {
        ""
    } else {
        "<input id=\"filter\" type=\"search\" placeholder=\"Filter\" aria-label=\"Filter the features by name\" \
         autocomplete=\"off\" spellcheck=\"false\">"
    };
    let count = match overview.features.len() {
        0 => String::new(),
        count => format!(" <span class=\"count\">{count}</span>"),
    };
    let deleted = deleted(&overview.deleted);
    let partly = if overview.is_whole {
        ""
    } else {
        "<p class=\"muted\">There are more files than were counted here: the numbers are too small.</p>"
    };
    format!(
        include_str!("page.html"),
        STYLE = STYLE,
        SCRIPT = SCRIPT,
        MARK = MARK,
        nonce = nonce,
        everybody = everybody,
        count = count,
        filter = filter,
        features = features,
        deleted = deleted,
        partly = partly,
    )
}

/// A channel.
fn row(shown: &Shown, repository: &str) -> String {
    let Shown {
        channel,
        summary,
        contents,
    } = shown;
    let release = summary
        .as_ref()
        .and_then(|summary| summary.release.as_ref());
    let goes = summary.as_ref().is_some_and(Summary::is_half_deleted);
    let state = match release {
        _ if goes => "<span class=\"pill danger\">half deleted</span>".to_owned(),
        Some(release) if release.rollout == 0 => {
            "<span class=\"pill warning\">taken back</span>".to_owned()
        }
        Some(release) if release.rollout < 100 => {
            format!(
                "<span class=\"pill\">{} % of clients</span>",
                release.rollout
            )
        }
        _ => String::new(),
    };
    let line = match release {
        Some(release) => release_line(release, repository),
        None if goes => {
            "Its clients are on their way back. The deletion is not finished.".to_owned()
        }
        None => "Nothing published yet".to_owned(),
    };
    let downloads = release.map(|release| downloads(channel, release));
    let holds = holds(contents);
    let name = Text(match channel {
        Channel::Stable => "Stable",
        Channel::Beta => "Beta",
        Channel::Feature(name) => name.as_str(),
    });
    let button = match channel {
        Channel::Stable | Channel::Beta => String::new(),
        Channel::Feature(_) => {
            let label = if goes { "Finish" } else { "Delete" };
            let what_goes = if goes && contents.files == 0 {
                "the old answers in the cache".to_owned()
            } else {
                amount(contents, ", ")
            };
            format!(
                "<button type=\"button\" data-name=\"{name}\" data-holds=\"{what_goes}\" data-goes=\"{goes}\" \
                 aria-label=\"{label} {name}\">{label}</button>",
            )
        }
    };
    format!(
        "<li><div class=\"what\"><h3>{name}{state}</h3><p>{line}</p></div>\
         <p class=\"holds\">{holds}</p><div class=\"get\">{}</div>\
         <div class=\"act\">{button}</div></li>",
        downloads.unwrap_or_default(),
    )
}

/// The version, the day and the commit.
fn release_line(release: &ReleaseSummary, repository: &str) -> String {
    let short: String = release.commit.chars().take(7).collect();
    let commit = if repository.is_empty() || short.is_empty() {
        format!("<code>{}</code>", Text(short))
    } else {
        format!(
            "<a href=\"https://github.com/{}/commit/{}\" title=\"The commit on GitHub\"><code>{}</code></a>",
            Text(repository),
            Text(&release.commit),
            Text(short),
        )
    };
    format!(
        "<span class=\"version\">{}</span> · <time datetime=\"{}\">{}</time> · {commit}",
        Text(&release.version),
        Text(&release.signed),
        Text(day(&release.signed)),
    )
}

/// `22 Dec 2026` of `2026-12-22T10:20:30Z`.
fn day(moment: &str) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let read = || {
        let mut parts = moment.split_once('T')?.0.split('-');
        let year = parts.next()?;
        let month: usize = parts.next()?.parse().ok()?;
        let day: u8 = parts.next()?.parse().ok()?;
        Some(format!(
            "{day} {} {year}",
            MONTHS.get(month.checked_sub(1)?)?
        ))
    };
    read().unwrap_or_else(|| moment.to_owned())
}

/// The platforms there are packages for, in the order they are shown.
const PLATFORMS: [(&str, &str); 4] = [
    ("windows-x86_64", "Windows"),
    ("windows-aarch64", "Windows ARM"),
    ("macos-arm64", "Mac"),
    ("macos-x86_64", "Mac Intel"),
];

/// The links to the packages of a release.
fn downloads(channel: &Channel, release: &ReleaseSummary) -> String {
    let version = parse_version(&release.version);
    let place = |platform: &String| PLATFORMS.iter().position(|(name, _)| name == platform);
    let mut platforms: Vec<&String> = release.platforms.iter().collect();
    // One that is not in the list comes last, under its own name.
    platforms.sort_by_key(|platform| place(platform).unwrap_or(PLATFORMS.len()));
    let link = |platform: &String| {
        let file = package_name(version.as_ref()?, platform)?;
        let shown = place(platform).map_or(platform.as_str(), |at| PLATFORMS[at].1);
        Some(format!(
            "<a href=\"/client/{channel}/{}\" aria-label=\"Download {} {} for {}\">{}</a>",
            Text(file),
            Text(channel),
            Text(&release.version),
            Text(shown),
            Text(shown),
        ))
    };
    platforms.into_iter().filter_map(link).collect()
}

fn holds(contents: &Contents) -> String {
    if contents.files == 0 {
        return String::new();
    }
    let versions = counted(contents.versions.len(), "version");
    format!("{versions}<span> · {}</span>", amount(contents, " · "))
}

/// How much goes with a channel.
fn amount(contents: &Contents, between: &str) -> String {
    let files = counted(contents.files, "file");
    format!("{files}{between}{}", size(contents.bytes))
}

fn counted(count: usize, what: &str) -> String {
    let end = if count == 1 { "" } else { "s" };
    format!("{count} {what}{end}")
}

/// A size with at most one digit after the point.
fn size(bytes: u64) -> String {
    let (unit, name) = match bytes {
        0..1_000_000 => (1_000, "kB"),
        1_000_000..1_000_000_000 => (1_000_000, "MB"),
        _ => (1_000_000_000, "GB"),
    };
    let tenths = (bytes * 10).div_ceil(unit);
    if tenths >= 100 || tenths % 10 == 0 {
        format!("{} {name}", tenths.div_ceil(10))
    } else {
        format!("{}.{} {name}", tenths / 10, tenths % 10)
    }
}

fn deleted(names: &[Channel]) -> String {
    if names.is_empty() {
        return String::new();
    }
    let list: Vec<String> = names.iter().map(|name| Text(name).to_string()).collect();
    format!(
        "<details><summary>Deleted before: {}</summary><p>{}</p></details>",
        names.len(),
        list.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_stays_a_text() {
        let text = Text("<b onclick='x'>\"&amp;").to_string();
        assert_eq!(text, "&lt;b onclick=&#39;x&#39;&gt;&quot;&amp;amp;");
    }

    #[test]
    fn sizes_and_days_are_short() {
        for (bytes, shown) in [
            (0, "0 kB"),
            (1, "0.1 kB"),
            (999, "1 kB"),
            (1_234_000, "1.3 MB"),
            (48_211_968, "49 MB"),
            (412_000_000, "412 MB"),
            (2_500_000_000, "2.5 GB"),
        ] {
            assert_eq!(size(bytes), shown, "{bytes}");
        }
        assert_eq!(day("2026-12-22T10:20:30Z"), "22 Dec 2026");
        assert_eq!(day("2026-01-02T10:20:30Z"), "2 Jan 2026");
        for odd in ["", "T", "2026-13-02T", "2026-00-02T", "a-b-cT", "2026-1"] {
            assert_eq!(day(odd), odd);
        }
    }
}
