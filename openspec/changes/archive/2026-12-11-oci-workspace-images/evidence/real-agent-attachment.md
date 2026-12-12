# Real-agent filesystem attachment follow-up

## Scope and result

On 2026-12-11, a privately owned QEMU/KVM VM booted the kernel and modified copy of the control fixture initramfs, mounted a separate ext4 disk at `/workspace`, and ran the **unmodified real Nestlet agent**. A separate host harness used the real runtime to negotiate control v1 and explicitly execute `/workspace/probe`, a static executable on the added disk. The guest process observed cwd `/workspace/work`, `DEMO=chosen`, uid 0, gid 0 and a marker on the disk. Its separately streamed stdout and stderr preserved NUL and non-UTF-8 bytes; the reported exit was code 7. An invalid cwd was rejected. A second identified process was stopped, its exit observed and its guest PID checked absent. The runtime stopped its VM and removed its instance directory; the fixture base image retained its original hash.

This demonstrates **mounting a filesystem and executing a file by its guest path**, not applying the disk as the process root or OCI filesystem, applying OCI defaults, or selecting an identity. Both agent and workload used the boot guest root and uid/gid 0; `/etc` and other absolute paths remain relative to that guest root. The extra disk was added by an experiment-only QEMU wrapper and mounted by an experiment-only PID 1; it is **not managed or cleaned up by the production runtime**. The disk remains in the private scratch directory. Guest unmount was not tested; VM shutdown was forced. No OCI layout or materializer was involved. This result is neither a security guarantee nor approval of a protocol or trust-boundary change.

The VM had `network: None`. DNS was not tested; no host resolver, host firewall, Docker socket, host mounts or sudo were used. The experiment did not modify the original fixture or repository. It used only its own VM and guest processes; the retained scratch directory was mode 700.

## Observations

The final run was bounded by `timeout -k 5s 90s`. Its retained `run4.log` recorded:

```text
directory=/tmp/nestlet-3414397-0
negotiated=true running=true
result=Exited(Code(7)) stdout=[99, 119, 100, 61, 47, 119, 111, 114, 107, 115, 112, 97, 99, 101, 47, 119, 111, 114, 107, 32, 117, 105, 100, 61, 48, 32, 103, 105, 100, 61, 48, 32, 101, 110, 118, 61, 99, 104, 111, 115, 101, 110, 32, 109, 97, 114, 107, 101, 114, 61, 115, 101, 112, 97, 114, 97, 116, 101, 45, 100, 105, 115, 107, 10, 111, 117, 116, 0, 255, 10] stderr=[101, 114, 114, 0, 254, 10]
hold_pid=56
hold_stop_confirmed=true hold_result=Exited(Signal(15))
leader_absent_check=Exited(Code(0))
invalid_cwd_rejected=true
stop=Ok(()) directory_exists=false
harness_exit=0
```

The harness asserted stdout started with `cwd=/workspace/work uid=0 gid=0 env=chosen marker=separate-disk\n` and ended with `out\0\xff\n`, and stderr equaled `err\0\xfe\n`. Guest PID 56 was the `hold-identified` process leader, not a host PID. After confirmed stop and `wait`, the fixture's `/process check-child` checked that PID was absent in the guest. This does not establish that descendants escaping the process group have disappeared. `is_running=true` was checked before execution, and the runtime reported successful stop and removal of its own instance directory.

The first two attempts timed out waiting for readiness, with `StartError { cleanup: None, pending: None, preparation: None }`. Serial logging in the second showed the ext4 disk mounted, followed by `fixture init: mount: Device or resource busy`: the wrapper had mounted devtmpfs, then the fixture init attempted to mount it again. The wrapper was corrected to unmount that guest devtmpfs after mounting the disk and before execing the original init. The corrected `run3.log` succeeded; `run4.log` additionally tested stop and leader disappearance. The failed starts reported no pending runtime cleanup; no guest process success was claimed for them.

## Existing contract

`crates/nestlet-protocol/proto/control.proto` defines `StartRequest` with only `argv`, `cwd`, `env`, and `ignore_output`: it has no rootfs, uid, gid or supplementary-groups selector. `crates/nestlet-agent/src/main.rs:134-137` rejects a negotiation version different from its `VERSION`. In `crates/nestlet-agent/src/process.rs:166-221`, the agent validates argv and cwd, builds `Command::new(&request.argv[0])`, sets cwd, clears and supplies the environment, creates a process group and uses null stdin. That start path does not change root or identity. `crates/nestlet-runtime/src/process.rs:15` exposes the host request, and `crates/nestlet-runtime/src/qemu/launch.rs` attaches the boot overlay and control device, with networking optional; it does not manage this extra disk.

Running an absolute path under a mount does not establish OCI `User`, `WorkingDir` or `Env` semantics or make image-absolute paths resolve inside the image. An actual adaptation needs explicit compatibility and trust-boundary decisions and, where required, human approval; this experiment chooses and approves none.

## Inputs, provenance and versions

Historical fixture: `/tmp/nestlet-reviewfix.VwUaZlie/a`. It is temporary and may disappear; the experiment is **not independent of it**. `crates/nestlet-runtime/tests/fixtures/control/README.md` documents the control fixture construction and pinned agent provenance, and `crates/nestlet-runtime/tests/fixtures/control/{init.c,process.c}` describe the fixture init and process modes. The `SHA256SUMS` check passed for kernel, initramfs and base disk. The artifact hashes identify bytes, not independent authentication. Historical private scratch and logs: `/tmp/nestlet-agent-followup.n5rkxJYv`; its Cargo lock, source and binaries may also disappear. The harness linked the runtime from this checkout, and used a scratch-local target directory.

Host Linux 7.3.8-1-cachyos x86_64; QEMU 11.1.4; Rust 1.99.1 (58cf8f9c3 2026-10-13) for the harness; GCC 16.2.1 with static libc; e2fsprogs 1.47.4; GNU cpio 2.15; gzip 1.15; protoc 36.2; accessible `/dev/kvm`. Cached Cargo dependencies were available offline. No claim is made for other machines or fixture availability.

```text
08450c2a4dfd0fb752ad917b56d0c49b9a7f5b3ee92a614e5d3b824009cc4cba  fixture/bzImage
2dcc26e4cb02c7a711380f620438dae04f067d089755d14f9be58be678278932  fixture/initramfs.cpio.gz
a868962514df6e6678042c72d4eebca7b842a2e4edd1df7e00bdf626a6fac15c  fixture/base.qcow2, before and after
aa708bc1f4b1c09ac2fe709f96527db4b0318a1e6c94f84027a658d4e35b1713  extracted agent
3b8f395b66b52ea0bd0bc0304399e8ca2ff09dede8d5acde246eba617fc19165  extracted fixture-init
c718db03d5a260bf010bbb4f1ba728dcddad5864aac89bbf8474c041aaf61fbf  init.c
1c148b179fb73727b0ec7816b31e17ca3d285f460631ebc364c325564a06f2b3  compiled init
7759c494d90fc03460dddfad3eb43fc2b2a9d8a404f3e83fd8a3da270368d3c7  probe.c
e2097e681cbf96ba037c17787dea29c4b4800af604cf5495237a3eb8e1d7c3d2  compiled probe
57dd43f4d10d2e9dfd8256236db9c15edbd7ff32ec85a95bad6ce07c4c76c3b4  modified initramfs.gz
051e95116c46d758072f2db39686c46bd1fcbe3964f134a93c33c08d045805bd  src/main.rs
3cb770260b53674119c474b0079b8b1da9509db1f7720a495e0400a1b50f477e  QEMU wrapper
5728016cf84d995abd21430bfe7035ca83fd90a32e972e8958469c767667d642  Cargo.toml
6b9e56bd13167ded152a42e645802f465f5351c86154c87f66ea3d3e1105062e  Cargo.lock
d047799bd31c4176ae8fbf2a910f8a650fa61683445e28e6c4780cba3f189258  ext4 disk before first boot
e66a7dbfead53bfb6e19aed4ee7c3048211edf8af35137f5c76b27f260438455  ext4 disk before run3
013c55bb3ae5feb00e0d5be4a066034a034a971f8a04a4f3587273643b07b7f0  ext4 disk after run4
```

The writable disk was reused across attempts; no immediate pre-run4 disk hash was recorded. cpio timestamps and filesystem metadata are not normalized, so rebuilt outputs need not have identical hashes.

## Reproduction using retained private inputs

The retained wrapper hardcodes the historical scratch path, adds the owned ext4 disk as a second virtio drive and writes a serial log there. Run only if that exact directory, disk, fixture, checkout and dependencies are available and exclusively owned; never reuse an active disk or touch other people's QEMU processes. This is a historical recipe, not a self-contained fixture:

```sh
D=/tmp/nestlet-agent-followup.n5rkxJYv
F=/tmp/nestlet-reviewfix.VwUaZlie/a
(cd "$F" && sha256sum -c SHA256SUMS)
cd "$D"
CARGO_TARGET_DIR="$D/target" rustup run 1.99.1 cargo build --offline
SCRATCH="$D" timeout -k 5s 90s "$D/target/debug/agent-followup"
sha256sum "$F/base.qcow2" "$D/workspace.ext4"
```

The original assembly extracted the fixture initramfs into a new private empty `root` with `gzip -dc "$F/initramfs.cpio.gz" | cpio -id --quiet --no-absolute-filenames`, renamed its `init` to `fixture-init`, and created `root/workspace`. The sources below were compiled with static GCC. The disk was created only inside the private scratch directory from `fs/probe`, `fs/work` and `fs/marker`. To rebuild in a *new empty, exclusively owned* scratch directory, adjust the absolute paths in the retained harness and wrapper and use:

```sh
mkdir -p "$D/root" "$D/fs/work" "$D/src" "$D/bin"
(cd "$D/root" && gzip -dc "$F/initramfs.cpio.gz" | cpio -id --quiet --no-absolute-filenames)
mv "$D/root/init" "$D/root/fixture-init"
mkdir "$D/root/workspace"
gcc -static -Os -Wall -Wextra -Werror "$D/init.c" -o "$D/root/init"
gcc -static -Os -Wall -Wextra -Werror "$D/probe.c" -o "$D/fs/probe"
printf 'separate-disk\n' > "$D/fs/marker"
truncate -s 48M "$D/workspace.ext4"
mkfs.ext4 -q -F -d "$D/fs" "$D/workspace.ext4"
(cd "$D/root" && find . -print0 | cpio --null -o -H newc --quiet | gzip -n > "$D/initramfs.gz")
```

This assumes the source files, Cargo manifest, lock and wrapper are copied from retained scratch; their contents and hashes are part of the inputs, and the old absolute paths must be adjusted for a new scratch. Never run `truncate` or `mkfs` on an existing or shared disk. The recorded wrapper was:

```sh
#!/bin/sh
exec /usr/bin/qemu-system-x86_64 "$@" -drive file=/tmp/nestlet-agent-followup.n5rkxJYv/workspace.ext4,if=virtio,format=raw -serial file:/tmp/nestlet-agent-followup.n5rkxJYv/serial.log
```

The scratch manifest contains `nestlet-runtime={path="/data/projects/nestlet-oci/crates/nestlet-runtime"}` in a separate package, and its lock file is the recorded temporary input. The following are the exact guest sources:

### `init.c`

```c
#include <sys/mount.h>
#include <unistd.h>
#include <stdio.h>
int main(void) {
 if (mount("devtmpfs", "/dev", "devtmpfs", 0, 0) || mount("/dev/vdb", "/workspace", "ext4", 0, 0) || umount("/dev")) {perror("attachment"); return 1;}
 execl("/fixture-init", "/fixture-init", (char*)0); perror("exec init"); return 1;
}
```

### `probe.c`

```c
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>
#include <string.h>
int main(void) { char cwd[512]; char marker[80]; FILE *f=fopen("/workspace/marker","r"); if(!f || !fgets(marker,sizeof marker,f) || !getcwd(cwd,sizeof cwd)) return 4; fclose(f); printf("cwd=%s uid=%ld gid=%ld env=%s marker=%s",cwd,(long)getuid(),(long)getgid(),getenv("DEMO")?getenv("DEMO"):"<missing>",marker); fwrite("out\0\377\n",1,6,stdout); fwrite("err\0\376\n",1,6,stderr); return 7; }
```

### `src/main.rs`

```rust
use nestlet_runtime::{Workspace,WorkspaceConfig,ProcessRequest,ProcessOutcome,ExitStatus,LogMode};
use std::{path::PathBuf,sync::{Arc,Mutex},time::Duration};
fn main(){
 let d=PathBuf::from(std::env::var_os("SCRATCH").unwrap()); let f=PathBuf::from("/tmp/nestlet-reviewfix.VwUaZlie/a");
 let mut w=Workspace::start(WorkspaceConfig{qemu:d.join("bin/qemu-system-x86_64"),qemu_img:"/usr/bin/qemu-img".into(),kernel:f.join("bzImage"),initramfs:d.join("initramfs.gz"),base_image:f.join("base.qcow2"),network:None,proxy:None,startup_timeout:Duration::from_secs(30),shutdown_timeout:Duration::from_secs(10)}).expect("start");
 let dir=w.directory().to_owned(); println!("directory={}",dir.display());
 let outcome=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||{
 w.enable_control(Duration::from_secs(10)).unwrap(); println!("negotiated=true running={}",w.is_running().unwrap());
 let out=Arc::new(Mutex::new(Vec::new())); let err=Arc::new(Mutex::new(Vec::new())); let a=out.clone(); let b=err.clone();
 let req=ProcessRequest{argv:vec!["/workspace/probe".into()],cwd:"/workspace/work".into(),env:vec![("DEMO".into(),"chosen".into())],use_proxy:false};
 let p=w.spawn(req,LogMode::Callbacks{stdout:Box::new(move |x|{a.lock().unwrap().extend_from_slice(x);Ok(())}),stderr:Box::new(move |x|{b.lock().unwrap().extend_from_slice(x);Ok(())})},Duration::from_secs(10)).unwrap();
 let result=p.wait(); let o=out.lock().unwrap();let e=err.lock().unwrap(); println!("result={result:?} stdout={o:?} stderr={e:?}"); assert_eq!(result,ProcessOutcome::Exited(ExitStatus::Code(7))); assert!(o.starts_with(b"cwd=/workspace/work uid=0 gid=0 env=chosen marker=separate-disk\n")); assert!(o.ends_with(b"out\0\xff\n"));assert_eq!(&e[..],b"err\0\xfe\n");
 let (tx,rx)=std::sync::mpsc::channel(); let mut hold=w.spawn(ProcessRequest{argv:vec!["/process".into(),"hold-identified".into()],cwd:"/workspace/work".into(),env:vec![],use_proxy:false},LogMode::Callbacks{stdout:Box::new(move |x|{let _=tx.send(x.to_vec());Ok(())}),stderr:Box::new(|_|Ok(()))},Duration::from_secs(10)).unwrap();
 let pid=String::from_utf8(rx.recv_timeout(Duration::from_secs(10)).unwrap()).unwrap().trim().to_string(); println!("hold_pid={pid}"); let confirmed=hold.stop(Duration::from_secs(10)).unwrap(); let held=hold.wait(); println!("hold_stop_confirmed={confirmed} hold_result={held:?}"); assert!(confirmed);
 let check=w.spawn(ProcessRequest{argv:vec!["/process".into(),"check-child".into()],cwd:"/".into(),env:vec![("NESTLET_TEST_CHILD_PID".into(),pid)],use_proxy:false},LogMode::Ignore,Duration::from_secs(10)).unwrap().wait(); println!("leader_absent_check={check:?}"); assert_eq!(check,ProcessOutcome::Exited(ExitStatus::Code(0)));
 let bad=w.spawn(ProcessRequest{argv:vec!["/workspace/probe".into()],cwd:"/workspace/absent".into(),env:vec![],use_proxy:false},LogMode::Ignore,Duration::from_secs(10)); println!("invalid_cwd_rejected={}",bad.is_err());assert!(bad.is_err());
 }));
 let stopped=w.stop(); println!("stop={stopped:?} directory_exists={}",dir.exists());assert!(stopped.is_ok()); assert!(!dir.exists()); if let Err(e)=outcome {std::panic::resume_unwind(e)}
}
```

## Unverified

DNS, guest network, proc/dev provisioning inside an OCI root, non-root or named users and groups, OCI layers, whiteouts and metadata, image command behavior, cache and multi-VM isolation, cleanup of the additional disk, teardown failures, stream backpressure, escaped descendants, and security boundaries were not tested. No repository verification suite was run for this external experiment. No human approval is implied.
