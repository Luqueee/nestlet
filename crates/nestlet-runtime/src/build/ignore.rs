//! The ignore patterns of a build context: a `.dockerignore`/`.gitignore` subset in which the
//! last pattern that matches a path decides. These rules are the contract of
//! `BuildHeader.ignore`; every SDK relies on them being applied here and nowhere else.
//!
//! shortcut: no `\` escapes and no `[...]` classes, add them when a caller needs them.

use std::collections::HashSet;

/// One element of a compiled pattern.
#[derive(Debug, PartialEq, Eq)]
enum Part {
    Literal(char),
    /// `*`: any run of characters but `/`.
    Star,
    /// `?`: one character but `/`.
    Any,
    /// `**/`: any number of whole directories, including none.
    Directories,
    /// A trailing `**`: anything, with `/`.
    Everything,
}

#[derive(Debug)]
struct Rule {
    negated: bool,
    directory_only: bool,
    parts: Vec<Part>,
}

/// The characters `.` does not match in a JavaScript regular expression, which is what
/// `**` meant when the SDKs applied these patterns themselves.
fn line_end(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

fn compile(pattern: &str) -> Vec<Part> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut parts = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '*' if chars.get(i + 1) == Some(&'*') => {
                if chars.get(i + 2) == Some(&'/') {
                    parts.push(Part::Directories);
                    i += 3;
                } else {
                    parts.push(Part::Everything);
                    i += 2;
                }
                continue;
            }
            '*' => parts.push(Part::Star),
            '?' => parts.push(Part::Any),
            c => parts.push(Part::Literal(c)),
        }
        i += 1;
    }
    parts
}

fn trim(line: &str) -> &str {
    // JavaScript's `trim` also strips the byte order mark.
    line.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

fn rule(line: &str) -> Option<Rule> {
    let mut text = trim(line);
    if text.is_empty() || text.starts_with('#') {
        return None;
    }
    let negated = text.starts_with('!');
    if negated {
        text = &text[1..];
    }
    let directory_only = text.ends_with('/');
    if directory_only {
        text = &text[..text.len() - 1];
    }
    // A slash anywhere but the end anchors the pattern; otherwise it matches at any depth.
    let anchored = text.contains('/');
    text = text.strip_prefix('/').unwrap_or(text);
    if text.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    if !anchored {
        parts.push(Part::Directories);
    }
    parts.extend(compile(text));
    Some(Rule {
        negated,
        directory_only,
        parts,
    })
}

/// Whether `parts` match all of `text`. `seen` remembers the (part, offset) pairs that failed,
/// which bounds the work by their product however many stars a pattern has.
fn matches(parts: &[Part], text: &[char], seen: &mut HashSet<(usize, usize)>) -> bool {
    fn go(
        parts: &[Part],
        at: usize,
        text: &[char],
        from: usize,
        seen: &mut HashSet<(usize, usize)>,
    ) -> bool {
        let Some(part) = parts.get(at) else {
            return from == text.len();
        };
        if seen.contains(&(at, from)) {
            return false;
        }
        let rest = &text[from..];
        let found = match part {
            Part::Literal(c) => rest.first() == Some(c) && go(parts, at + 1, text, from + 1, seen),
            Part::Any => {
                rest.first().is_some_and(|c| *c != '/') && go(parts, at + 1, text, from + 1, seen)
            }
            Part::Star => (0..=rest.iter().take_while(|c| **c != '/').count())
                .any(|n| go(parts, at + 1, text, from + n, seen)),
            Part::Everything => (0..=rest.iter().take_while(|c| !line_end(**c)).count())
                .any(|n| go(parts, at + 1, text, from + n, seen)),
            Part::Directories => {
                go(parts, at + 1, text, from, seen)
                    || rest
                        .iter()
                        .enumerate()
                        .take_while(|(_, c)| !line_end(**c))
                        .filter(|(_, c)| **c == '/')
                        .any(|(n, _)| go(parts, at + 1, text, from + n + 1, seen))
            }
        };
        if !found {
            seen.insert((at, from));
        }
        found
    }
    go(parts, 0, text, 0, seen)
}

/// The compiled patterns of one build.
#[derive(Debug, Default)]
pub(crate) struct Ignore(Vec<Rule>);

impl Ignore {
    pub(crate) fn new<S: AsRef<str>>(patterns: &[S]) -> Self {
        Self(
            patterns
                .iter()
                .filter_map(|line| rule(line.as_ref()))
                .collect(),
        )
    }

    /// Whether the last pattern that matches `path` (relative to the context, `/`-separated)
    /// excludes it; `directory` tells what `path` is.
    pub(crate) fn excludes(&self, path: &str, directory: bool) -> bool {
        let text: Vec<char> = path.chars().collect();
        let mut ignored = false;
        for rule in &self.0 {
            if (!rule.directory_only || directory)
                && matches(&rule.parts, &text, &mut HashSet::new())
            {
                ignored = !rule.negated;
            }
        }
        ignored
    }
}

#[cfg(test)]
#[path = "../../tests/unit/build_ignore.rs"]
mod tests;
