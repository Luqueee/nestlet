//! Name conversions and option lookups the languages share.

use prost_reflect::{DynamicMessage, FieldDescriptor};

use super::context::Context;
use super::model::{field_options_type, option};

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

pub(crate) fn camel(snake: &str) -> String {
    let mut out = String::new();
    let mut up = false;
    for c in snake.chars() {
        if c == '_' {
            up = true;
        } else if up {
            out.push(c.to_ascii_uppercase());
            up = false;
        } else {
            out.push(c);
        }
    }
    out
}

/// The `(nestlet.field)` options of a request or reply field; the defaults when it has none.
pub(crate) fn field_opts(cx: &Context, f: &FieldDescriptor) -> DynamicMessage {
    option(&f.options(), &cx.ext.field)
        .unwrap_or_else(|| DynamicMessage::new(field_options_type(cx.ext)))
}
