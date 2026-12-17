//! Name conversions the languages share.

/// Upper snake case of a CamelCase name: `MachineState` is `MACHINE_STATE`.
pub(crate) fn upper_snake(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            out.push('_');
        }
        out.push(c.to_ascii_uppercase());
    }
    out
}
