//! Docstrings of a proto file.

use super::WIDTH;
use crate::core::Docs;

impl Docs {
    /// The comment as a docstring indented by `indent`; empty when there is none.
    pub(crate) fn docstring(&self, path: &[i32], indent: &str) -> String {
        self.comment(path)
            .map(|comment| docstring(comment, indent))
            .unwrap_or_default()
    }
}

/// `text` as a docstring whose paragraphs are refilled to the line width: the proto files are
/// wrapped for a shorter prefix.
pub(super) fn docstring(text: &str, indent: &str) -> String {
    let text = text.replace('\\', "\\\\").replace("\"\"\"", "\\\"\\\"\\\"");
    let width = WIDTH - indent.len();
    let mut lines = Vec::new();
    let mut line = String::from("\"\"\"");
    let mut start = true;
    for source in text.trim().lines() {
        if source.trim().is_empty() {
            lines.push(std::mem::take(&mut line));
            lines.push(String::new());
            start = true;
        }
        for word in source.split_whitespace() {
            if !start && line.chars().count() + 1 + word.chars().count() > width {
                lines.push(std::mem::take(&mut line));
            } else if !start {
                line.push(' ');
            }
            line.push_str(word);
            start = false;
        }
    }
    // A closing quote right after a quote would end the string early.
    if lines.is_empty() && !line.ends_with('"') && line.chars().count() + 3 <= width {
        return format!("{indent}{line}\"\"\"\n");
    }
    lines.push(line);
    lines.push("\"\"\"".to_owned());
    lines
        .iter()
        .map(|l| format!("{indent}{l}").trim_end().to_owned() + "\n")
        .collect()
}
