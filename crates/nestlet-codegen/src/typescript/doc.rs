//! JSDoc blocks of a proto file.

use crate::core::Docs;

impl Docs {
    /// The comment as a JSDoc block indented by `indent`; empty when there is none.
    pub(crate) fn jsdoc(&self, path: &[i32], indent: &str) -> String {
        let Some(comment) = self.comment(path) else {
            return String::new();
        };
        let lines: Vec<String> = comment
            .trim_end()
            .lines()
            .map(|l| l.strip_prefix(' ').unwrap_or(l).replace("*/", "*\\/"))
            .collect();
        if let [line] = lines.as_slice() {
            return format!("{indent}/** {line} */");
        }
        let body: Vec<String> = lines
            .iter()
            .map(|l| format!("{indent} * {l}").trim_end().to_owned())
            .collect();
        format!("{indent}/**\n{}\n{indent} */", body.join("\n"))
    }
}
