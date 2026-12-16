//! Typed commands that start another Freefall agent, and text the shell
//! joins over a line break. Port of `starts_freefall_agent`,
//! `at_command_position` and `join_continuations` in
//! `freefall/safety/gate.py` (public #298 and #322).
//!
//! The patterns are Python's own (`pyagent.rs`). An engine error (the
//! backtrack limit) reads as the agent starting with its checks off, so it
//! denies: fails closed like `deny.rs`.

use std::sync::OnceLock;

use fancy_regex::{Regex, RegexBuilder};
use freefall_pycompat::pattern::{Flags, translate};
use freefall_pycompat::text::is_space;

use crate::deny::{BACKTRACK_LIMIT, normalize_for_deny};
use crate::pyagent;
use crate::rules::{Action, LINE_BREAKS};

struct Patterns {
    agent: Regex,
    end: Regex,
    quoted: Regex,
    checks_off: Regex,
}

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| {
        let build = |src: &str, ignore_case: bool, verbose: bool| {
            let flags = Flags {
                ignore_case,
                verbose,
                ..Flags::default()
            };
            RegexBuilder::new(&translate(src, flags))
                .backtrack_limit(BACKTRACK_LIMIT)
                .build()
                .expect("agent pattern compiles")
        };
        Patterns {
            agent: build(pyagent::FREEFALL_AGENT, true, true),
            end: build(pyagent::COMMAND_END, false, false),
            quoted: build(pyagent::QUOTED, false, false),
            checks_off: build(pyagent::CHECKS_OFF, true, false),
        }
    })
}

/// A backslash before any character that types as Return: both gone, the
/// lines joined with nothing between them.
fn drop_continuations(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek().is_some_and(|n| LINE_BREAKS.contains(n)) {
            chars.next();
        } else {
            out.push(c);
        }
    }
    out
}

/// The text as the shell reads it after a backslash before a line break:
/// `su\` Return `do` is `sudo`. CR LF counts as one break.
pub fn join_continuations(text: &str) -> String {
    drop_continuations(&text.replace("\\\r\n", ""))
}

/// Whether a shell starts a new command at byte `start`: the start of the
/// text or of a line, or after ; & | $(, also opening a subshell or backtick
/// substitution there. Mid-sentence Markdown code and prose are not.
pub fn at_command_position(text: &str, start: usize) -> bool {
    let lead = |c: char| " \t'\"(`".contains(c) || is_space(c);
    let before = text[..start].trim_end_matches(lead);
    let skipped = &text[before.len()..start];
    match before.chars().next_back() {
        None => return true,
        Some(c) if ";&|".contains(c) || LINE_BREAKS.contains(&c) => return true,
        Some('$') if text[before.len()..].starts_with('(') => return true,
        _ => {}
    }
    skipped.chars().any(|c| LINE_BREAKS.contains(&c))
}

fn scan(text: &str) -> Result<Option<Action>, Box<fancy_regex::Error>> {
    let p = patterns();
    // Separators inside quotes do not end the command. Each masked
    // character is one ASCII byte for another, so offsets stay the same.
    let mut masked = String::with_capacity(text.len());
    let mut last = 0;
    for m in p.quoted.find_iter(text) {
        let m = m?;
        masked.push_str(&text[last..m.start()]);
        masked.extend(m.as_str().chars().map(|c| if ";&|`)".contains(c) { ' ' } else { c }));
        last = m.end();
    }
    masked.push_str(&text[last..]);
    let mut found = None;
    for m in p.agent.find_iter(text) {
        let m = m?;
        let end = p.end.find_from_pos(&masked, m.end())?.map_or(text.len(), |e| e.start());
        if at_command_position(text, m.start()) && p.checks_off.is_match(&text[m.end()..end])? {
            return Ok(Some(Action::Deny));
        }
        found = Some(Action::Confirm);
    }
    Ok(found)
}

/// Deny when the text runs a Freefall agent with its checks off, Confirm
/// when it runs one at all, else None.
pub fn starts_freefall_agent(text: &str) -> Option<Action> {
    let first = drop_continuations(text);
    let second = drop_continuations(&normalize_for_deny(text));
    let mut found = None;
    for (i, t) in [&first, &second].into_iter().enumerate() {
        if i == 1 && second == first {
            break;
        }
        match scan(t) {
            Err(_) | Ok(Some(Action::Deny)) => return Some(Action::Deny),
            Ok(Some(a)) => found = Some(a),
            Ok(None) => {}
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_ask_and_agents_without_checks_are_refused() {
        for (text, want) in [
            ("freefall run --live --text hi", Some(Action::Confirm)),
            ("freefall run --live --yes-live", Some(Action::Deny)),
            ("cd x && python3 -m freefall serve --no-confirm", Some(Action::Deny)),
            ("to try it, type freefall run --yes-live there", Some(Action::Confirm)),
            ("freefall doctor", None),
            ("the freefall project runs", None),
        ] {
            assert_eq!(starts_freefall_agent(text), want, "{text}");
        }
    }

    #[test]
    fn continuations_join_like_the_shell() {
        assert_eq!(join_continuations("su\\\ndo ls"), "sudo ls");
        assert_eq!(join_continuations("su\\\r\ndo ls"), "sudo ls");
        assert_eq!(join_continuations("a\\b"), "a\\b");
    }
}
