//! Go documentation comments of a proto file.

use crate::core::Docs;

impl Docs {
    /// The comment as Go `//` lines indented by `indent`; empty when there is none.
    pub(crate) fn go_comment(&self, path: &[i32], indent: &str) -> String {
        let Some(comment) = self.comment(path) else {
            return String::new();
        };
        comment
            .trim_end()
            .lines()
            .map(|l| match l.trim() {
                "" => format!("{indent}//\n"),
                text => format!("{indent}// {text}\n"),
            })
            .collect()
    }
}
