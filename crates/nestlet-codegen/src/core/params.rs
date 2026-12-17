//! The plugin parameter: a comma-separated list.

/// What the plugin parameter selects.
pub struct Params {
    /// `lang=<name>`: the target language; TypeScript when absent.
    pub language: String,
    pub models: bool,
    pub client: bool,
    pub plans: bool,
    pub reasons: bool,
    pub requests: bool,
    /// `wire=<where>`: where the wire bindings are, as the language names it (a directory
    /// relative to the output file for TypeScript, an import path for Go).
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
            models: false,
            client: false,
            plans: false,
            reasons: false,
            requests: false,
            wire: ".".into(),
            package: "nestlet".into(),
            model: String::new(),
        };
        for item in parameter.split(',').filter(|item| !item.is_empty()) {
            match item {
                "models" => params.models = true,
                "client" => params.client = true,
                "plans" => params.plans = true,
                "reasons" => params.reasons = true,
                "requests" => params.requests = true,
                _ => match (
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
                },
            }
        }
        if !params.models && !params.requests && !params.client && !params.plans && !params.reasons
        {
            params.models = true;
            params.reasons = true;
            params.plans = true;
            params.client = true;
            params.requests = true;
        }
        Ok(params)
    }
}
