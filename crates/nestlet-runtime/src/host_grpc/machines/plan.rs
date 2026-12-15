//! A build plan as the Dockerfile the host validates and runs. The SDKs send the plan; nothing
//! but this module decides what text it becomes.

use super::wire::{self, build_run, build_step};

/// A newline would end the instruction and start another one.
fn line_break(text: &str) -> bool {
    text.contains(['\0', '\n', '\r'])
}

fn space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

/// A double-quoted Dockerfile word; `\`, `"` and `$` are escaped so the value stays literal.
fn quoted(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        if matches!(c, '\\' | '"' | '$') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

fn json<T: serde::Serialize + ?Sized>(value: &T) -> String {
    serde_json::to_string(value).expect("strings serialize")
}

fn base(reference: &str) -> Result<(), String> {
    if reference.is_empty() || reference.contains(space) || reference.contains('\0') {
        return Err("base must be a non-empty image reference without whitespace".into());
    }
    Ok(())
}

fn exec(what: &str, command: &wire::BuildExec) -> Result<String, String> {
    match command.argv.first() {
        Some(program) if !program.is_empty() => Ok(json(&command.argv)),
        _ => Err(format!("{what} must be a non-empty array of strings")),
    }
}

fn variables(what: &str, vars: &[wire::BuildVar]) -> Result<Vec<(String, String)>, String> {
    vars.iter()
        .map(|var| {
            if var.name.is_empty()
                || var
                    .name
                    .contains(|c: char| c == '=' || c == '\0' || space(c))
            {
                return Err(format!(
                    "{what} names must be non-empty without \"=\", whitespace or NUL"
                ));
            }
            if line_break(&var.value) {
                return Err(format!(
                    "{what}: the value of {} must not contain line breaks",
                    var.name
                ));
            }
            Ok((var.name.clone(), quoted(&var.value)))
        })
        .collect()
}

fn run(step: &wire::BuildRun) -> Result<String, String> {
    match &step.form {
        Some(build_run::Form::Shell(command)) => {
            if command.trim().is_empty() || line_break(command) {
                return Err("run must be a non-empty command without line breaks".into());
            }
            Ok(format!("RUN {command}"))
        }
        Some(build_run::Form::Exec(command)) => Ok(format!("RUN {}", exec("run", command)?)),
        None => Err("run needs a command".into()),
    }
}

fn copy(step: &wire::BuildCopy) -> Result<String, String> {
    let (source, destination) = (&step.source, &step.destination);
    if source.is_empty() || source.starts_with('/') || source.contains('\0') {
        return Err("copy source must be a non-empty path relative to the context".into());
    }
    if source.split('/').any(|part| part == "..") {
        return Err("copy source must not contain \"..\" segments".into());
    }
    if destination.is_empty() || destination.contains('\0') {
        return Err("copy destination must be a non-empty path".into());
    }
    Ok(format!("COPY {}", json(&[source, destination])))
}

fn instructions(step: &build_step::Step) -> Result<Vec<String>, String> {
    Ok(match step {
        build_step::Step::Run(step) => vec![run(step)?],
        build_step::Step::Copy(step) => vec![copy(step)?],
        build_step::Step::Env(step) => variables("env", &step.vars)?
            .into_iter()
            .map(|(name, value)| format!("ENV {name}={value}"))
            .collect(),
        build_step::Step::Workdir(path) => {
            if !path.starts_with('/') || line_break(path) {
                return Err("workdir must be an absolute path without line breaks".into());
            }
            vec![format!("WORKDIR {path}")]
        }
        build_step::Step::User(user) => {
            if user.is_empty() || user.contains(|c: char| c == '\0' || space(c)) {
                return Err("user must be a non-empty name or id without whitespace".into());
            }
            vec![format!("USER {user}")]
        }
        build_step::Step::Entrypoint(command) => {
            vec![format!("ENTRYPOINT {}", exec("entrypoint", command)?)]
        }
        build_step::Step::Command(command) => vec![format!("CMD {}", exec("command", command)?)],
        build_step::Step::Labels(step) => variables("label", &step.vars)?
            .into_iter()
            .map(|(name, value)| format!("LABEL {name}={value}"))
            .collect(),
    })
}

/// The Dockerfile of a plan: `FROM`, one `ARG` per argument, then the steps in the order they
/// were declared. A refusal says which step broke which rule.
pub(super) fn dockerfile(plan: &wire::BuildPlan) -> Result<String, String> {
    base(&plan.base)?;
    let mut lines = vec![format!("FROM {}", plan.base)];
    for (name, value) in variables("arg", &plan.args)? {
        lines.push(format!("ARG {name}={value}"));
    }
    for (index, step) in plan.steps.iter().enumerate() {
        let step = step
            .step
            .as_ref()
            .ok_or_else(|| format!("step {}: it holds nothing", index + 1))?;
        lines.extend(instructions(step).map_err(|error| format!("step {}: {error}", index + 1))?);
    }
    Ok(lines.join("\n") + "\n")
}

/// The `copy` sources of a plan, relative to the context.
pub(super) fn copy_sources(plan: &wire::BuildPlan) -> Vec<&str> {
    plan.steps
        .iter()
        .filter_map(|step| match &step.step {
            Some(build_step::Step::Copy(copy)) => Some(copy.source.as_str()),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
#[path = "../../../tests/unit/build_plan.rs"]
mod tests;
