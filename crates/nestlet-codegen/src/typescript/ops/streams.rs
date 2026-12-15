//! Operations over streaming methods: a header, then data parts, moved between a caller and the
//! wire. `Stream.via` in `api/nestlet/options.proto` names the data path; the code of each path
//! is fixed here so that every SDK builds it the same way.

use prost_reflect::{DynamicMessage, Kind, MessageDescriptor, MethodDescriptor};

use crate::core::Context;
use crate::core::model::{flag, text};

use super::{Arg, Op, OptionType, Uses, collect_options};

/// One operation over a streaming method, and whether the machine handle owns it.
pub struct Built {
    pub op: Op,
    pub handle: bool,
}

/// The frames of a stream whose caller supplies every part after the header.
pub const SUPPORT_PARTS: &str = r#"
async function* framedParts<H, P>(header: H, parts: AsyncIterable<P>) {
  yield { part: { case: 'header' as const, value: header } };
  for await (const part of parts) yield { part };
}
"#;

pub const SUPPORT_FRAMES: &str = r#"
async function* framed<T>(header: T, chunks: AsyncIterable<Uint8Array>) {
  yield { part: { case: 'header' as const, value: header } };
  for await (const data of chunks) yield { part: { case: 'data' as const, value: data } };
}

async function joined(chunks: AsyncIterable<{ readonly data: Uint8Array }>): Promise<Uint8Array> {
  const parts: Uint8Array[] = [];
  let size = 0;
  for await (const { data } of chunks) {
    parts.push(data);
    size += data.length;
  }
  const bytes = new Uint8Array(size);
  let at = 0;
  for (const part of parts) {
    bytes.set(part, at);
    at += part.length;
  }
  return bytes;
}
"#;

pub const SUPPORT_FILE_CHECKS: &str = r#"
const chunkBytes = 1 << 20;

function absolutePath(field: string, value: unknown): string {
  if (typeof value !== 'string' || !value.startsWith('/') || value.includes('\0'))
    throw new MachineConfigError(field, 'must be an absolute path without NUL');
  return value;
}

function fileMode(mode = 0): number {
  if (!Number.isInteger(mode) || mode < 0 || mode > 0o7777)
    throw new MachineConfigError('mode', 'must be an integer from 0 to 0o7777');
  return mode;
}

function readBound(maxBytes: number | undefined): number | undefined {
  if (maxBytes !== undefined && (!Number.isSafeInteger(maxBytes) || maxBytes < 1))
    throw new MachineConfigError('maxBytes', 'must be a positive integer');
  return maxBytes;
}

function bytesOf(data: unknown): Uint8Array {
  if (typeof data === 'string') return Buffer.from(data, 'utf8');
  if (data instanceof Uint8Array) return data;
  throw new MachineConfigError('data', 'must be a Uint8Array or a string');
}

async function* slices(data: Uint8Array): AsyncGenerator<Uint8Array> {
  for (let at = 0; at < data.length; at += chunkBytes) yield data.subarray(at, at + chunkBytes);
}
"#;

pub const SUPPORT_LOCAL_FILE: &str = r#"
/** The local file as it was opened: never a link, and regular. */
async function localFile(path: unknown): Promise<{ handle: FileHandle; size: number }> {
  if (typeof path !== 'string' || !path || path.includes('\0'))
    throw new MachineConfigError('localPath', 'must be a non-empty path without NUL');
  // O_NONBLOCK keeps a FIFO from blocking the open; the stat below refuses it.
  const flags = constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK;
  const handle = await open(path, flags).catch(() => {
    throw new MachineConfigError('localPath', 'must be an existing regular file, not a link');
  });
  try {
    const stat = await handle.stat();
    if (!stat.isFile())
      throw new MachineConfigError('localPath', 'must be an existing regular file, not a link');
    return { handle, size: stat.size };
  } catch (error) {
    await handle.close();
    throw error;
  }
}

const changed = () => new MachineConfigError('localPath', 'changed size while uploading');

/** Sends exactly `size` bytes; a file that changed meanwhile aborts the call before it completes. */
async function* fileChunks(handle: FileHandle, size: number): AsyncGenerator<Uint8Array> {
  let sent = 0;
  for (;;) {
    // A fresh buffer per chunk: the transport may still hold the previous one. One byte more
    // than the file fits, so growth shows as an excess read.
    const buffer = Buffer.allocUnsafe(Math.min(chunkBytes, size - sent + 1));
    const { bytesRead } = await handle.read(buffer, 0, buffer.length, null);
    if (bytesRead === 0) break;
    sent += bytesRead;
    if (sent > size) throw changed();
    yield buffer.subarray(0, bytesRead);
  }
  if (sent !== size) throw changed();
}
"#;

pub const SUPPORT_ARCHIVE_FILE: &str = r#"
async function regularFile(path: unknown): Promise<{ handle: FileHandle; size: bigint }> {
  const wire = text('path', path);
  const handle = await open(wire, 'r').catch(() => {
    throw new MachineConfigError('path', 'must be an existing regular file');
  });
  try {
    const stat = await handle.stat({ bigint: true });
    if (!stat.isFile()) throw new MachineConfigError('path', 'must be an existing regular file');
    return { handle, size: stat.size };
  } catch (error) {
    await handle.close();
    throw error;
  }
}
"#;

pub const SUPPORT_NEW_FILE: &str = r#"
async function* archiveData(
  chunks: AsyncIterable<{ readonly part: { readonly case: string | undefined; readonly value?: unknown } }>,
): AsyncGenerator<Uint8Array> {
  for await (const chunk of chunks) {
    if (chunk.part.case !== 'data') throw new Error('Invalid Nestlet image archive');
    yield chunk.part.value as Uint8Array;
  }
}

/** Writes `chunks` to a private temporary file beside `path`, then links it into place. */
async function writeNew(path: string, chunks: AsyncIterable<Uint8Array>): Promise<void> {
  const partial = `${path}.partial-${randomBytes(8).toString('hex')}`;
  const handle = await open(partial, 'wx', 0o600);
  try {
    try {
      for await (const chunk of chunks) await handle.writeFile(chunk);
      await handle.sync();
    } finally {
      await handle.close();
    }
    // A link, unlike a rename, never replaces a file created since the caller's check.
    await link(partial, path).catch((error: unknown) => {
      if (error instanceof Error && 'code' in error && error.code === 'EEXIST')
        throw new MachineConfigError('path', 'already exists');
      throw error;
    });
  } finally {
    await unlink(partial).catch(() => undefined);
  }
}
"#;

fn deadline_of(o: &DynamicMessage) -> String {
    super::deadline(o)
}

fn header_of(request: &MessageDescriptor) -> Result<MessageDescriptor, String> {
    match request.get_field_by_name("header").map(|f| f.kind()) {
        Some(Kind::Message(m)) => Ok(m),
        _ => Err(format!("{}: no `header` part", request.full_name())),
    }
}

pub fn build(
    cx: &Context,
    method: &MethodDescriptor,
    o: &DynamicMessage,
    s: &DynamicMessage,
    uses: &mut Uses,
    option_types: &mut Vec<OptionType>,
) -> Result<Built, String> {
    let via = text(s, "via");
    let name = text(s, "name");
    let operation = text(s, "operation");
    let rpc = super::lower_first(method.name());
    let timeout = deadline_of(o);
    let gate = text(s, "gate");
    let limit = text(s, "limit");
    let too_large = match text(s, "too_large") {
        k if k.is_empty() => format!("new MachineError({operation:?}, resourceExhausted)"),
        k => format!("new MachineError({operation:?}, resourceExhausted, {{ kind: {k:?} }})"),
    };
    let signal = if flag(s, "cancel") {
        "options.signal ? AbortSignal.any([t.signal, options.signal]) : t.signal"
    } else {
        "t.signal"
    };
    let options_ty = text(s, "options");
    let request = method.input();
    let header = header_of(&request).or_else(|_| Ok::<_, String>(request.clone()))?;
    if !options_ty.is_empty() {
        let a = Arg {
            kind: "options".into(),
            ty: options_ty.clone(),
            cancel: flag(s, "cancel"),
            name: "options".into(),
            error_field: "options".into(),
        };
        collect_options(cx, &header, &a, option_types)?;
    }
    uses.text = true;
    uses.stream = true;
    let call = |expr: &str| format!("(await t.machines()).{expr}");
    let (params, ret, body) = match via.as_str() {
        "bytes_out" => {
            uses.file_checks = true;
            (
                format!("path: string, options: {options_ty} = {{}}"),
                "Uint8Array".to_owned(),
                vec![
                    "const pathValue = absolutePath('path', path);".into(),
                    "const maxBytes = readBound(options.maxBytes);".into(),
                    format!("const capabilities = await gate({operation:?}, {gate:?});"),
                    format!("if (maxBytes !== undefined && maxBytes > capabilities.{limit})"),
                    format!("  throw new MachineConfigError('maxBytes', 'must not exceed the host {limit}');"),
                    "const request = { machineId: id, path: pathValue, maxBytes: BigInt(maxBytes ?? 0) };".into(),
                    format!(
                        "return mapped({operation:?}, async () => joined({}));",
                        call(&format!("download(Machines.method.{rpc}, request, {signal}, {timeout})"))
                    ),
                ],
            )
        }
        "bytes_in" | "local_file" => {
            uses.file_checks = true;
            let local = via == "local_file";
            uses.local_file |= local;
            let send = format!(
                "return mapped({operation:?}, async () => toFileWriteResult(await {}));",
                call(&format!(
                    "upload(Machines.method.{rpc}, framed(header, chunks), {signal}, {timeout})"
                ))
            );
            let tail = vec!["const header = { machineId: id, path: pathValue, mode };".to_owned()];
            let mut body = if local {
                vec![
                    "const pathValue = absolutePath('remotePath', remotePath);".to_owned(),
                    "const mode = fileMode(options.mode);".into(),
                    "const { handle, size } = await localFile(localPath);".into(),
                    "try {".into(),
                    format!(
                        "  if (size > (await gate({operation:?}, {gate:?})).{limit}) throw {too_large};"
                    ),
                    "  const chunks = fileChunks(handle, size);".into(),
                ]
            } else {
                vec![
                    "const pathValue = absolutePath('path', path);".to_owned(),
                    "const mode = fileMode(options.mode);".into(),
                    "const bytes = bytesOf(data);".into(),
                    format!("const capabilities = await gate({operation:?}, {gate:?});"),
                    format!("if (bytes.length > capabilities.{limit}) throw {too_large};"),
                    "const chunks = slices(bytes);".into(),
                ]
            };
            body.extend(
                tail.into_iter()
                    .map(|l| if local { format!("  {l}") } else { l }),
            );
            if local {
                body.push(format!("  {}", send.replace("return", "return await")));
                body.push("} finally {".into());
                body.push("  await handle.close();".into());
                body.push("}".into());
            } else {
                body.push(send);
            }
            (
                if local {
                    format!("localPath: string, remotePath: string, options: {options_ty} = {{}}")
                } else {
                    format!("path: string, data: Uint8Array | string, options: {options_ty} = {{}}")
                },
                "FileWriteResult".to_owned(),
                body,
            )
        }
        "archive_file" => {
            uses.archive_file = true;
            (
                format!("path: string, options: {options_ty} = {{}}"),
                "Image".to_owned(),
                vec![
                    "const tag = options.tag === undefined ? '' : text('tag', options.tag);".into(),
                    "const { handle, size } = await regularFile(path);".into(),
                    "try {".into(),
                    format!("  const capabilities = await gate({operation:?}, {gate:?});"),
                    format!("  if (size > capabilities.{limit}) throw {too_large};"),
                    "  const chunks = handle.createReadStream({ highWaterMark: 1 << 20, autoClose: false });".into(),
                    format!("  const signal = {signal};"),
                    format!(
                        "  return await mapped({operation:?}, async () => toImage(await {}));",
                        call(&format!(
                            "upload(Machines.method.{rpc}, framed({{ tag }}, chunks), signal, {timeout})"
                        ))
                    ),
                    "} finally {".into(),
                    "  await handle.close();".into(),
                    "}".into(),
                ],
            )
        }
        "new_file" => {
            uses.new_file = true;
            uses.image = true;
            uses.host_check = true;
            (
                format!("image: Image | string, path: string, options: {options_ty} = {{}}"),
                "void".to_owned(),
                vec![
                    "const pathValue = text('path', path);".into(),
                    "if (await lstat(pathValue).then(() => true, () => false))".into(),
                    "  throw new MachineConfigError('path', 'already exists');".into(),
                    "const imageValue = imageTarget('image', image);".into(),
                    format!("const capabilities = await gate({operation:?}, {gate:?});"),
                    "if (imageValue.hostId !== '' && imageValue.hostId !== capabilities.hostId)".into(),
                    "  throw new MachineConfigError('image', 'was issued by another host');".into(),
                    format!("const signal = {signal};"),
                    "const request = { hostId: imageValue.hostId, reference: imageValue.reference };".into(),
                    format!(
                        "await mapped({operation:?}, async () => writeNew(pathValue, archiveData({})));",
                        call(&format!(
                            "download(Machines.method.{rpc}, request, signal, {timeout})"
                        ))
                    ),
                ],
            )
        }
        "parts" => {
            let out = cx.model_name(&method.output()).unwrap_or_default();
            let mut schema = |m: &MessageDescriptor| {
                let name = format!("{}Schema", m.name());
                uses.parts
                    .push((crate::core::stem(&m.parent_file()), name.clone()));
                format!("MessageInitShape<typeof {name}>")
            };
            let mut variants = Vec::new();
            for f in request.fields().filter(|f| f.name() != "header") {
                let ty = match f.kind() {
                    Kind::Message(m) => schema(&m),
                    Kind::Bytes => "Uint8Array".to_owned(),
                    other => {
                        return Err(format!("{}: {other:?} is not a stream part", f.full_name()));
                    }
                };
                variants.push(format!(
                    "{{ readonly case: {:?}; readonly value: {ty} }}",
                    super::camel(f.name())
                ));
            }
            let header_ty = schema(&header);
            (
                format!(
                    "request: {header_ty}, parts: AsyncIterable<{}>, signal: AbortSignal",
                    variants.join(" | ")
                ),
                out.clone(),
                vec![format!(
                    "return mapped({operation:?}, async () => to{out}(await {}));",
                    call(&format!(
                        "upload(Machines.method.{rpc}, framedParts(request, parts), signal, {timeout})"
                    ))
                )],
            )
        }
        other => {
            return Err(format!(
                "{}: unknown stream via `{other}`",
                method.full_name()
            ));
        }
    };
    let handle = flag(s, "handle");
    Ok(Built {
        op: Op {
            doc: format!("    /** {} */", text(s, "doc")),
            name: name.rsplit('.').next().unwrap_or(&name).to_owned(),
            params,
            ret,
            body,
            sync: false,
            state: Vec::new(),
            group: name
                .contains('.')
                .then(|| name.split('.').next().unwrap_or_default().to_owned()),
            gated: !gate.is_empty(),
            on_handle: String::new(),
            hidden: flag(s, "internal"),
        },
        handle,
    })
}
