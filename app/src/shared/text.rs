//! Text from an agent as it is shown, and the lines made of it.

use agentkeys_channel::{Grant, Level, Pending, Scope};
use chrono::{DateTime, Utc};
use std::collections::BTreeMap;
use std::fmt::Write;

/// Characters that are not seen but change what is: controls, direction
/// marks, zero width and other invisible characters.
fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{feff}' | '\u{ffa0}'
            | '\u{fff0}'..='\u{fffb}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e007f}')
}

/// Letters that run from right to left.
fn rtl(c: char) -> bool {
    matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{fefe}'
        | '\u{10800}'..='\u{10fff}' | '\u{1e800}'..='\u{1efff}')
}

fn write_line(out: &mut String, line: &str) {
    // Shown in the order it was written, as the web screen does with
    // `unicode-bidi: bidi-override`. Only where needed, so that a copy of
    // anything else is clean. A direction mark of the agent's own cannot
    // end it: those are written out.
    if line.contains(rtl) {
        out.push('\u{202d}');
    }
    for c in line.chars() {
        match c {
            '\t' => out.push_str("    "),
            c if hidden(c) => {
                // Writing to a `String` does not fail.
                let _ = write!(out, "[U+{:04X}]", c as u32);
            }
            c => out.push(c),
        }
    }
}

/// Text of several lines from an agent.
pub(crate) fn block(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        write_line(&mut out, line.strip_suffix('\r').unwrap_or(line));
    }
    out
}

/// A name or another text that has one line: it cannot add lines of its own.
pub(crate) fn line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    write_line(&mut out, &text.replace(['\r', '\n'], " "));
    out
}

/// Who asks.
pub(crate) fn asker(q: &Pending) -> String {
    match q.client.as_str() {
        "" => line(&q.role),
        client => line(&format!("{} ({client})", q.role)),
    }
}

/// What a role would give, one line per secret.
pub(crate) fn gives(grants: &BTreeMap<String, Grant>) -> String {
    let word = |level| match level {
        Level::Off => "no",
        Level::Ask => "ask me",
        Level::Allow => "yes",
    };
    let lines: Vec<String> = grants
        .iter()
        .filter(|(_, g)| (g.read, g.write) != (Level::Off, Level::Off))
        .map(|(name, g)| {
            let (read, change) = (word(g.read), word(g.write));
            format!("{}: read {read}, change {change}", line(name))
        })
        .collect();
    if lines.is_empty() {
        "This role gives no access to any secret.".into()
    } else {
        lines.join("\n")
    }
}

pub(crate) fn minutes(seconds: u64) -> u64 {
    (seconds + 30) / 60
}

pub(crate) fn scope_line(seconds: u64, scope: Option<Scope>, secret: &str) -> String {
    let covers = match scope {
        Some(Scope::Read) => "reading with ",
        Some(Scope::Change) => "changing with ",
        None => "",
    };
    format!(
        "{} min covers {covers}{}, in this agent session only.",
        minutes(seconds),
        line(secret)
    )
}

pub(crate) fn countdown(expires_at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let ms = (expires_at - now).num_milliseconds().max(0);
    format!("Denied in {} s if you do not answer.", (ms + 500) / 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_characters_are_written_out() {
        assert_eq!(
            block("a\u{202e}b\u{200b}\u{0}\u{1b}\u{e0041}"),
            "a[U+202E]b[U+200B][U+0000][U+001B][U+E0041]"
        );
        assert_eq!(block("a\r\nb\rc\td"), "a\nb[U+000D]c    d");
        assert_eq!(line("git\nAllowed by you\r"), "git Allowed by you ");
        // Markup is only text.
        assert_eq!(block("**x** <b>y</b>"), "**x** <b>y</b>");
    }

    #[test]
    fn right_to_left_text_keeps_its_order() {
        assert_eq!(block("ab\nשלום"), "ab\n\u{202d}שלום");
        assert_eq!(line("مرحبا"), "\u{202d}مرحبا");
    }

    #[test]
    fn what_a_role_gives_is_one_line_per_secret() {
        let grant = |read, write| Grant { read, write };
        let grants = BTreeMap::from([
            ("a\nb".to_string(), grant(Level::Allow, Level::Ask)),
            ("none".to_string(), grant(Level::Off, Level::Off)),
            ("z".to_string(), grant(Level::Off, Level::Allow)),
        ]);
        assert_eq!(
            gives(&grants),
            "a b: read yes, change ask me\nz: read no, change yes"
        );
        assert_eq!(
            gives(&BTreeMap::new()),
            "This role gives no access to any secret."
        );
    }

    #[test]
    fn the_lines_say_what_the_web_screen_said() {
        assert_eq!(
            scope_line(900, Some(Scope::Change), "github"),
            "15 min covers changing with github, in this agent session only."
        );
        let now = Utc::now();
        let at = now + chrono::TimeDelta::milliseconds(119_600);
        assert_eq!(countdown(at, now), "Denied in 120 s if you do not answer.");
        assert_eq!(countdown(now, at), "Denied in 0 s if you do not answer.");
        let q = Pending {
            id: 1,
            role: "shop/builder".into(),
            client: "claude-code".into(),
            session: None,
            asked_at: now,
            kind: agentkeys_channel::PendingKind::Unlock { expires_at: now },
        };
        assert_eq!(asker(&q), "shop/builder (claude-code)");
    }
}
