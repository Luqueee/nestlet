//! The plugin parameter: a comma-separated list.

/// What the plugin parameter selects.
pub struct Params {
    /// `lang=<name>`: the target language; TypeScript when absent.
    pub language: String,
    /// `wire=<where>`: where the wire bindings are, as the language names it (a directory
    /// relative to the output file for TypeScript, an import path for Go, a package for Python).
    pub wire: String,
    /// `package=<name>`: the package name of the output, for languages that have one.
    pub package: String,
    /// `model=<import path>`: Go only; the machines models go into this subpackage (its last
    /// element is the package name) and the root package aliases them. Empty: flat output.
    pub model: String,
}

impl Params {
    pub fn parse(parameter: &str) -> Result<Self, String> {
        let mut params = Params {
            language: "typescript".into(),
            wire: ".".into(),
            package: "nestlet".into(),
            model: String::new(),
        };
        for item in parameter.split(',').filter(|item| !item.is_empty()) {
            match (
                item.strip_prefix("lang="),
                item.strip_prefix("wire="),
                item.strip_prefix("package="),
                item.strip_prefix("model="),
            ) {
                (Some(name), _, _, _) => params.language = name.to_owned(),
                (_, Some(dir), _, _) => params.wire = dir.trim_end_matches('/').to_owned(),
                (_, _, Some(name), _) => params.package = name.to_owned(),
                (_, _, _, Some(path)) => params.model = path.to_owned(),
                _ => return Err(format!("unknown parameter `{item}`")),
            }
        }
        Ok(params)
    }
}
