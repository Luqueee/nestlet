//! Operations over a streaming method: how the data crosses between the caller and the stream,
//! by the `via` of the annotation.

use prost_reflect::{DynamicMessage, Kind, MessageDescriptor, MethodDescriptor};

use super::{Option_, capability, deadline, option_members, rpc};
use crate::core::Context;
use crate::core::model::{flag, text};
use crate::go::{exported, indent, local, pb_field, pb_message, quote};

pub struct Built {
    pub code: String,
    /// The group of the handle the method belongs to (`files`); empty for a client method.
    pub group: String,
    pub options: Option<(String, Vec<Option_>)>,
}

fn header_of(request: &MessageDescriptor) -> Result<MessageDescriptor, String> {
    match request.get_field_by_name("header").map(|f| f.kind()) {
        Some(Kind::Message(m)) => Ok(m),
        _ => Err(format!("{}: no `header` part", request.full_name())),
    }
}

/// `refuse(...)` for a size above the limit.
fn too_large(operation: &str, kind: &str) -> String {
    if kind.is_empty() {
        format!(
            "refuse({}, codes.ResourceExhausted, KindResourceExhausted)",
            quote(operation)
        )
    } else {
        format!(
            "refuse({}, codes.ResourceExhausted, Kind{})",
            quote(operation),
            crate::go::member(kind)
        )
    }
}

pub fn build(
    cx: &Context,
    method: &MethodDescriptor,
    o: &DynamicMessage,
    s: &DynamicMessage,
) -> Result<Built, String> {
    let via = text(s, "via");
    let name = text(s, "name");
    let operation = text(s, "operation");
    let gate = text(s, "gate");
    let limit = exported(&crate::core::camel(&text(s, "limit")));
    let large = too_large(&operation, &text(s, "too_large"));
    let request = method.input();
    let output = method.output();
    let rpc_name = rpc(method);
    let timeout = deadline(o, "req");
    let (group, short) = match name.split_once('.') {
        Some((g, n)) => (g.to_owned(), n.to_owned()),
        None => (String::new(), name.clone()),
    };
    let internal = flag(s, "internal");
    let go_name = if internal {
        local(&short)
    } else {
        exported(&short)
    };
    let doc = text(s, "doc");
    let doc = if doc.is_empty() {
        String::new()
    } else {
        format!("// {doc}\n")
    };
    let options_ty = text(s, "options");
    let header = header_of(&request).unwrap_or_else(|_| request.clone());
    let members = if options_ty.is_empty() {
        Vec::new()
    } else {
        option_members(cx, &header)?
    };
    let with_options = !members.is_empty();
    let option_param = if with_options {
        format!(", options *{options_ty}")
    } else {
        String::new()
    };
    let option_init = if with_options {
        format!("if options == nil {{\n\toptions = &{options_ty}{{}}\n}}\n")
    } else {
        String::new()
    };
    let gate_call = |ret_err: &str| {
        format!(
            "capabilities, err := c.gate(ctx, {}, {}, \"\")\nif err != nil {{\n\t{ret_err}\n}}\n",
            quote(&operation),
            capability(&gate)
        )
    };
    let part_type = |field: &str| format!("wire.{}_{}", pb_message(&request), pb_field(field));
    let call_ctx =
        format!("callCtx, cancel := context.WithTimeout(ctx, {timeout})\ndefer cancel()\n");
    let fail = |ret: &str| format!("{ret}failure(ctx, {}, err)", quote(&operation));
    let (receiver, prelude) = if group.is_empty() {
        ("(c *Client)".to_owned(), String::new())
    } else {
        (
            "(f MachineFiles)".to_owned(),
            "m := f.m\nc := m.client\n".to_owned(),
        )
    };
    let (params, ret, body) = match via.as_str() {
        "bytes_out" => {
            let body = format!(
                "{prelude}{option_init}if err := absolutePath(\"path\", path); err != nil {{\n\treturn nil, err\n}}\n{}if options.MaxBytes > capabilities.{limit} {{\n\treturn nil, &ConfigError{{Field: \"maxBytes\", Problem: \"must not exceed the host {}\"}}\n}}\nreq := &wire.{}{{MachineId: m.id, Path: path, MaxBytes: options.MaxBytes}}\n{call_ctx}stream, err := c.wire.{rpc_name}(callCtx, req)\nif err != nil {{\n\t{}\n}}\ndata, err := readAll(stream)\nif err != nil {{\n\t{}\n}}\nreturn data, nil\n",
                gate_call("return nil, err"),
                crate::core::camel(&text(s, "limit")),
                pb_message(&request),
                fail("return nil, "),
                fail("return nil, ")
            );
            (
                format!("path string{option_param}"),
                "([]byte, error)".to_owned(),
                body,
            )
        }
        "bytes_in" | "local_file" => {
            let model = cx
                .model_name(&output)
                .ok_or("the write result is not a model")?;
            let chunk = pb_message(&request);
            let header_ty = pb_message(&header);
            let local_file = via == "local_file";
            let send_header = format!(
                "\tif err := send(&wire.{chunk}{{Part: &{}{{Header: header}}}}); err != nil {{\n\t\treturn err\n\t}}\n",
                part_type("header")
            );
            let data_send = format!(
                "func(chunk []byte) error {{\n\t\treturn send(&wire.{chunk}{{Part: &{}{{Data: chunk}}}})\n\t}}",
                part_type("data")
            );
            let (path_arg, header_path) = if local_file {
                ("remotePath", "remotePath")
            } else {
                ("path", "path")
            };
            let checks = format!(
                "{prelude}{option_init}if err := absolutePath({}, {path_arg}); err != nil {{\n\treturn nil, err\n}}\nif err := fileMode(options.Mode); err != nil {{\n\treturn nil, err\n}}\n",
                quote(if local_file { "remotePath" } else { "path" })
            );
            let (open, size, feed) = if local_file {
                (
                    "file, size, err := openLocal(\"localPath\", localPath)\nif err != nil {\n\treturn nil, err\n}\ndefer file.Close()\n".to_owned(),
                    "size".to_owned(),
                    format!("\treturn pumpFile(\"localPath\", file, size, {data_send})\n"),
                )
            } else {
                (
                    String::new(),
                    "uint64(len(data))".to_owned(),
                    format!("\treturn pump(data, {data_send})\n"),
                )
            };
            let body = format!(
                "{checks}{open}{}if {size} > capabilities.{limit} {{\n\treturn nil, {large}\n}}\nheader := &wire.{header_ty}{{MachineId: m.id, Path: {header_path}, Mode: options.Mode}}\n{call_ctx}stream, err := c.wire.{rpc_name}(callCtx)\nif err != nil {{\n\t{}\n}}\nreply, err := upload(stream, func(send func(*wire.{chunk}) error) error {{\n{send_header}{feed}}})\nif err != nil {{\n\t{}\n}}\nreturn {}FromWire(reply)\n",
                gate_call("return nil, err"),
                fail("return nil, "),
                fail("return nil, "),
                local(&model)
            );
            let params = if local_file {
                format!("localPath, remotePath string{option_param}")
            } else {
                format!("path string, data []byte{option_param}")
            };
            (params, format!("(*{model}, error)"), body)
        }
        "archive_file" => {
            let model = cx
                .model_name(&output)
                .ok_or("the load result is not a model")?;
            let chunk = pb_message(&request);
            let header_ty = pb_message(&header);
            let fields: Vec<String> = header
                .fields()
                .filter_map(|f| {
                    text(&crate::go::ops::field_opts(cx, &f), "from")
                        .strip_prefix("options.")
                        .map(|m| format!("{}: options.{}", pb_field(f.name()), exported(m)))
                })
                .collect();
            let body = format!(
                "{option_init}file, size, err := openRegular(\"path\", path)\nif err != nil {{\n\treturn nil, err\n}}\ndefer file.Close()\n{}if size > capabilities.{limit} {{\n\treturn nil, {large}\n}}\n{call_ctx}stream, err := c.wire.{rpc_name}(callCtx)\nif err != nil {{\n\t{}\n}}\nreply, err := upload(stream, func(send func(*wire.{chunk}) error) error {{\n\theader := &wire.{header_ty}{{{}}}\n\tif err := send(&wire.{chunk}{{Part: &{}{{Header: header}}}}); err != nil {{\n\t\treturn err\n\t}}\n\treturn pumpReader(file, func(chunk []byte) error {{\n\t\treturn send(&wire.{chunk}{{Part: &{}{{Data: chunk}}}})\n\t}})\n}})\nif err != nil {{\n\t{}\n}}\nreturn {}FromWire(reply)\n",
                gate_call("return nil, err"),
                fail("return nil, "),
                fields.join(", "),
                part_type("header"),
                part_type("data"),
                fail("return nil, "),
                local(&model)
            );
            (
                format!("path string{option_param}"),
                format!("(*{model}, error)"),
                body,
            )
        }
        "new_file" => {
            let chunk_part = format!("wire.{}_{}", pb_message(&output), pb_field("data"));
            let body = format!(
                "if err := checkText(\"path\", path, \"\", \"\"); err != nil {{\n\treturn err\n}}\nif _, err := os.Lstat(path); err == nil {{\n\treturn &ConfigError{{Field: \"path\", Problem: \"already exists\"}}\n}}\nimageHost, imageReference, err := imageParts(\"image\", image)\nif err != nil {{\n\treturn err\n}}\n{}if imageHost != \"\" && imageHost != capabilities.HostID {{\n\treturn &ConfigError{{Field: \"image\", Problem: \"was issued by another host\"}}\n}}\nreq := &wire.{}{{HostId: imageHost, Reference: imageReference}}\n{call_ctx}stream, err := c.wire.{rpc_name}(callCtx, req)\nif err != nil {{\n\t{}\n}}\nerr = writeNew(path, func(write func([]byte) error) error {{\n\tfor {{\n\t\tchunk, err := stream.Recv()\n\t\tif errors.Is(err, io.EOF) {{\n\t\t\treturn nil\n\t\t}}\n\t\tif err != nil {{\n\t\t\treturn err\n\t\t}}\n\t\tdata, ok := chunk.GetPart().(*{chunk_part})\n\t\tif !ok {{\n\t\t\treturn invalidReply(\"image archive\")\n\t\t}}\n\t\tif err := write(data.Data); err != nil {{\n\t\t\treturn err\n\t\t}}\n\t}}\n}})\nreturn failure(ctx, {}, err)\n",
                gate_call("return err"),
                pb_message(&request),
                fail("return "),
                quote(&operation)
            );
            (
                "image ImageRef, path string".to_owned(),
                "error".to_owned(),
                body,
            )
        }
        "parts" => {
            let model = cx
                .model_name(&output)
                .ok_or("the build result is not a model")?;
            let chunk = pb_message(&request);
            let header_ty = pb_message(&header);
            let build_deadline = deadline(o, "header");
            let body = format!(
                "callCtx, cancel := context.WithTimeout(ctx, {build_deadline})\ndefer cancel()\nstream, err := c.wire.{rpc_name}(callCtx)\nif err != nil {{\n\t{}\n}}\nreply, err := upload(stream, func(send func(*wire.{chunk}) error) error {{\n\tif err := send(&wire.{chunk}{{Part: &{}{{Header: header}}}}); err != nil {{\n\t\treturn err\n\t}}\n\treturn fill(send)\n}})\nif err != nil {{\n\t{}\n}}\nreturn {}FromWire(reply)\n",
                fail("return nil, "),
                part_type("header"),
                fail("return nil, "),
                local(&model)
            );
            (
                format!(
                    "header *wire.{header_ty}, fill func(send func(*wire.{chunk}) error) error"
                ),
                format!("(*{model}, error)"),
                body,
            )
        }
        other => {
            return Err(format!(
                "{}: unknown stream via `{other}`",
                method.full_name()
            ));
        }
    };
    let comma = if params.starts_with(", ") { "" } else { ", " };
    let code = format!(
        "\n{doc}func {receiver} {go_name}(ctx context.Context{comma}{params}) {ret} {{\n{}}}\n",
        indent(&body, 1)
    );
    let _ = flag(s, "handle");
    Ok(Built {
        code,
        group,
        options: with_options.then_some((options_ty, members)),
    })
}
