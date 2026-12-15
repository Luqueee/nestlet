//! Offline Dockerfile validator: the host runs BuildKit's frontend on the
//! validated text, so anything that could fetch or escape is rejected here.

use std::collections::BTreeMap;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DockerfileError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for DockerfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for DockerfileError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Base {
    Scratch,
    Stage(usize),
    Image(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stage {
    pub name: Option<String>,
    pub base: Base,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Plan {
    pub stages: Vec<Stage>,
    /// Distinct external image references, in order of first use.
    pub bases: Vec<String>,
}

/// One logical instruction: 1-based starting line and whitespace tokens with
/// their byte offsets in the original text (keyword first).
struct Instr<'a> {
    line: usize,
    tokens: Vec<(usize, &'a str)>,
}

struct Scan<'a> {
    instrs: Vec<Instr<'a>>,
    /// Line of the first `# syntax=`/`# escape=` directive in the leading comments.
    directive: Option<(usize, &'static str)>,
}

fn directive(comment: &str) -> Option<&'static str> {
    let (name, _) = comment.trim_start_matches('#').split_once('=')?;
    match name.trim().to_ascii_lowercase().as_str() {
        "syntax" => Some("syntax"),
        "escape" => Some("escape"),
        _ => None,
    }
}

fn scan(text: &str) -> Scan<'_> {
    let mut instrs: Vec<Instr> = Vec::new();
    let mut found = None;
    let mut open = false;
    let mut offset = 0;
    for (index, raw) in text.split_inclusive('\n').enumerate() {
        let base = offset;
        offset += raw.len();
        let content = raw.trim_end_matches(['\n', '\r']);
        let trimmed = content.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            if !open && instrs.is_empty() && found.is_none() && trimmed.starts_with('#') {
                found = directive(trimmed).map(|name| (index + 1, name));
            }
            continue;
        }
        if !open {
            instrs.push(Instr {
                line: index + 1,
                tokens: Vec::new(),
            });
        }
        let body = content.trim_end();
        open = body.ends_with('\\');
        let body = body.strip_suffix('\\').unwrap_or(body);
        let tokens = &mut instrs.last_mut().unwrap().tokens;
        tokens.extend(body.split_whitespace().map(|token| {
            (
                base + token.as_ptr() as usize - content.as_ptr() as usize,
                token,
            )
        }));
    }
    Scan {
        instrs,
        directive: found,
    }
}

fn err(line: usize, message: impl Into<String>) -> DockerfileError {
    DockerfileError {
        line,
        message: message.into(),
    }
}

fn flag_error(line: usize, instruction: &str, flag: &str) -> DockerfileError {
    let name = flag.split('=').next().unwrap_or(flag);
    err(line, format!("{instruction} flag {name} is not supported"))
}

fn has_heredoc(args: &[(usize, &str)]) -> bool {
    args.iter().any(|(_, token)| {
        token.match_indices("<<").any(|(at, _)| {
            token[at + 2..]
                .chars()
                .next()
                .is_some_and(|c| c.is_alphabetic() || matches!(c, '_' | '"' | '\'' | '-'))
        })
    })
}

fn valid_stage_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

fn is_remote(source: &str) -> bool {
    let source = source.trim_matches(['[', ']', ',', '"', '\'']);
    source.starts_with("http://")
        || source.starts_with("https://")
        || source.starts_with("git@")
        || source.ends_with(".git")
}

pub(crate) fn parse(text: &str) -> Result<Plan, DockerfileError> {
    let scan = scan(text);
    if let Some((line, name)) = scan.directive {
        return Err(err(
            line,
            format!("parser directive # {name}= is not supported"),
        ));
    }
    let mut stages: Vec<Stage> = Vec::new();
    let mut bases: Vec<String> = Vec::new();
    let mut last_line = 1;
    for Instr { line, tokens } in &scan.instrs {
        let line = *line;
        last_line = line;
        let keyword = tokens[0].1.to_ascii_uppercase();
        let args = &tokens[1..];
        match keyword.as_str() {
            "FROM" | "RUN" | "COPY" | "ENV" | "WORKDIR" | "CMD" | "ENTRYPOINT" | "LABEL"
            | "USER" | "EXPOSE" | "ARG" => {}
            "ADD" => return Err(err(line, "ADD is not supported, use COPY")),
            _ => {
                return Err(err(line, format!("instruction {keyword} is not supported")));
            }
        }
        if stages.is_empty() && keyword != "FROM" && keyword != "ARG" {
            return Err(err(line, "the first instruction must be FROM"));
        }
        if let Some((_, flag)) = args.first().filter(|(_, t)| t.starts_with("--"))
            && (keyword == "FROM" || keyword == "RUN")
        {
            return Err(flag_error(line, &keyword, flag));
        }
        match keyword.as_str() {
            "FROM" => {
                let (image, name) = match args {
                    [] => return Err(err(line, "FROM requires arguments")),
                    [(_, image)] => (*image, None),
                    [(_, image), (_, kw), (_, name)] if kw.eq_ignore_ascii_case("as") => {
                        (*image, Some(*name))
                    }
                    _ => return Err(err(line, "FROM expects `image [AS name]`")),
                };
                if image.contains('$') {
                    return Err(err(line, "variables in FROM are not supported"));
                }
                if let Some(name) = name {
                    if !valid_stage_name(name) {
                        return Err(err(line, format!("invalid stage name {name}")));
                    }
                    if stages.iter().any(|s| {
                        s.name
                            .as_deref()
                            .is_some_and(|n| n.eq_ignore_ascii_case(name))
                    }) {
                        return Err(err(line, format!("duplicate stage name {name}")));
                    }
                }
                let base = if image.eq_ignore_ascii_case("scratch") {
                    Base::Scratch
                } else if let Some(at) = stages.iter().position(|s| {
                    s.name
                        .as_deref()
                        .is_some_and(|n| n.eq_ignore_ascii_case(image))
                }) {
                    Base::Stage(at)
                } else {
                    if !bases.iter().any(|b| b == image) {
                        bases.push(image.to_string());
                    }
                    Base::Image(image.to_string())
                };
                stages.push(Stage {
                    name: name.map(str::to_string),
                    base,
                });
            }
            "RUN" => {
                if has_heredoc(args) {
                    return Err(err(line, "here-documents are not supported"));
                }
                if args.is_empty() {
                    return Err(err(line, "RUN requires a command"));
                }
            }
            "COPY" => {
                let flags = args.iter().take_while(|(_, t)| t.starts_with("--")).count();
                for (_, flag) in &args[..flags] {
                    let (name, value) = flag.split_once('=').unwrap_or((flag, ""));
                    match name {
                        "--chown" | "--chmod" => {}
                        "--from" => {
                            let earlier = &stages[..stages.len() - 1];
                            let known =
                                earlier.iter().any(|s| {
                                    s.name
                                        .as_deref()
                                        .is_some_and(|n| n.eq_ignore_ascii_case(value))
                                }) || value.parse::<usize>().is_ok_and(|i| i < earlier.len());
                            if !known {
                                return Err(err(line, "COPY --from an image is not supported"));
                            }
                        }
                        _ => return Err(flag_error(line, "COPY", flag)),
                    }
                }
                let args = &args[flags..];
                if has_heredoc(args) {
                    return Err(err(line, "here-documents are not supported"));
                }
                if args.is_empty() {
                    return Err(err(line, "COPY requires arguments"));
                }
                if args.iter().any(|(_, t)| is_remote(t)) {
                    return Err(err(line, "remote sources are not supported"));
                }
            }
            _ => {
                if args.is_empty() {
                    return Err(err(line, format!("{keyword} requires arguments")));
                }
            }
        }
    }
    if stages.is_empty() {
        return Err(err(last_line, "no FROM instruction found"));
    }
    Ok(Plan { stages, bases })
}

/// Replaces only the image reference of `FROM` lines whose reference is a key.
pub(crate) fn rewrite_bases(text: &str, aliases: &BTreeMap<String, String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut done = 0;
    for Instr { tokens, .. } in scan(text).instrs {
        if !tokens[0].1.eq_ignore_ascii_case("from") {
            continue;
        }
        let Some(&(at, image)) = tokens[1..].iter().find(|(_, t)| !t.starts_with("--")) else {
            continue;
        };
        if let Some(alias) = aliases.get(image) {
            out.push_str(&text[done..at]);
            out.push_str(alias);
            done = at + image.len();
        }
    }
    out.push_str(&text[done..]);
    out
}

#[cfg(test)]
#[path = "../../tests/unit/dockerfile.rs"]
mod tests;
