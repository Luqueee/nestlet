# Guest filesystem attachment spike

## Scope and result

On 2026-12-11, a KVM/QEMU guest booted a borrowed Linux kernel and a custom Rust initramfs, mounted a separate writable ext4 disk as `/workspace`, and explicitly ran `/probe work` within it. Guest PID 1 used guest root to mount `/proc`, bind guest devtmpfs, configure networking, write a resolver file and spawn the child after `chroot`, `chdir`, clearing supplementary groups, `setgid(2345)`, `setuid(1234)` and replacing its environment. This is not the Nestlet agent or protocol, not an OCI materialization, and not a security or isolation approval; chroot is not a security boundary.

The child observed the foreign-rootfs marker, cwd `/work`, `DEMO=explicit-value`, uid 1234, gid 2345, `/proc/self/status`, `/dev/null`, and the resolver contents. It exchanged `guest-hello` / `host-reply` with an owned host Unix listener via QEMU user-mode `guestfwd`, with `restrict=on`. Its stdout and stderr were visible on a **single combined serial console**; separated or binary-safe logging was not verified. DNS lookup, a default route and Internet egress were not tested. No Docker socket, host mounts or elevated host privileges were used.

The listener and QEMU had 55s and 45s deadlines, respectively. Both exited 0; the guest child reported status 0, and the owned Unix socket was confirmed removed. The owned disk and logs were retained. No explicit guest unmount or production cleanup/retry was tested. The first run failed with child status 101 because reading until EOF timed out despite reaching the host listener; the final source uses an exact-length response. QEMU exit 0 alone did not indicate guest success.

```text
qemu_exit=0 server_exit=0
HOST listening
HOST received="guest-hello\n"
INIT mounted separate /dev/vda; explicit spawn follows
WORK cwd=/work env=Ok("explicit-value") uid=1234 gid=2345
WORK foreign_marker=ok
WORK proc Uid: 1234 1234 1234 1234
WORK dev_null=ok resolv="nameserver 10.0.2.3\noptions timeout:1 attempts:1\n"
WORK stderr=visible
WORK guestfwd="host-reply\n"
INIT child_status=exit status: 0
INIT result=PASS
socket_cleanup=confirmed
```

Host: Linux 7.3.8-1-cachyos x86_64; QEMU 11.1.4; Rust 1.100.1 (20ddd0171 2026-11-25) with x86_64-unknown-linux-musl; mke2fs 1.47.4; GNU cpio 2.15; gzip 1.15; KVM accessible without sudo. The original fixture checksum verification passed. The kernel came from `/tmp/nestlet-reviewfix.VwUaZlie/a/bzImage`; its build provenance is described in `crates/nestlet-runtime/tests/fixtures/{control,guest}/README.md`. The original initramfs and base disk were not used. Image preparation and execution used local inputs without Internet access.

SHA-256 recorded before boot (the writable disk can change during boot; cpio timestamps and mkfs metadata are not normalized, so these identify this run rather than promising identical rebuilds):

```text
0cac6d8ccf4fa9b405ddd3149f2f3cd7a705b19c866c3cca35da48314dcb539a  probe.rs
9b0f1e4d9d934d498fa86a2569e4a887cc62e954b4977f61a17a06a69e7cb032  probe
24932b10f4e2c3c2a4aa25058bf9eb0759a6542954987879ac2ebd876da5fd61  initramfs.gz
783583372d0006d9e3bc8c4a36b0edfe9f1b78384bbfdff3e5e28d4fa573ae17  workspace.ext4 (pre-boot)
08450c2a4dfd0fb752ad917b56d0c49b9a7f5b3ee92a614e5d3b824009cc4cba  bzImage
```

Not tested: OCI config/defaults or layered extraction, automatic image commands, named users/groups, invalid contexts, two guests, cache/backing reuse, independent instance cleanup, inbound forwarding, protocol negotiation, process stop/cancellation and log backpressure. The resolver is written to the owned writable disk, not a shared image; the full guest devtmpfs bind exposes more devices than a minimal `/dev`. A reviewed guest/agent and protocol adaptation is needed; no such integration is established by this spike.

## Exact source and recipe

The following are the exact retained files from `/tmp/oci-guest-spike.A8ZQYrl7`, preserved without alterations. They are a historical experiment, **not portable instructions**: `run.sh` assumes an exclusively owned temporary directory containing these files, deletes/recreates `workspace.ext4` there, and uses the historical kernel path `/tmp/nestlet-reviewfix.VwUaZlie/a/bzImage`. Do not run it in a shared or valuable directory. The original command was `bash /tmp/oci-guest-spike.A8ZQYrl7/run.sh`. The recipe verifies the kernel hash, saves pre-boot hashes and logs, checks both process exits and `INIT result=PASS`; socket removal was checked separately after the script returned. The original logs and source were retained in that temporary directory when recorded.

### `probe.rs`

```rust
use std::{ffi::CString,fs,io::{Read,Write},net::{TcpStream,SocketAddr},os::unix::{net::UnixListener,process::CommandExt},process::Command,time::Duration};
use std::os::raw::{c_char,c_int,c_ulong,c_void};
unsafe extern "C" { fn mount(s:*const c_char,t:*const c_char,f:*const c_char,flags:c_ulong,d:*const c_void)->c_int; fn chroot(p:*const c_char)->c_int; fn chdir(p:*const c_char)->c_int; fn setgroups(n:usize,p:*const u32)->c_int; fn setgid(n:u32)->c_int; fn setuid(n:u32)->c_int; fn socket(d:c_int,t:c_int,p:c_int)->c_int; fn ioctl(fd:c_int,req:c_ulong,...)->c_int; fn close(fd:c_int)->c_int; fn reboot(cmd:c_int)->c_int; }
fn c(s:&str)->CString { CString::new(s).unwrap() }
fn m(s:&str,t:&str,f:&str,flags:u64) { let r=unsafe{mount(c(s).as_ptr(),c(t).as_ptr(),c(f).as_ptr(),flags,std::ptr::null())}; assert_eq!(r,0,"mount {s} {t}: {}",std::io::Error::last_os_error()); }
fn net() { unsafe { let fd=socket(2,2,0); assert!(fd>=0); let mut r=[0u8;40]; r[..4].copy_from_slice(b"eth0"); assert_eq!(ioctl(fd,0x8913,r.as_mut_ptr()),0,"get flags {}",std::io::Error::last_os_error()); let flags=u16::from_ne_bytes([r[16],r[17]])|1; r[16..18].copy_from_slice(&flags.to_ne_bytes()); assert_eq!(ioctl(fd,0x8914,r.as_mut_ptr()),0,"set flags {}",std::io::Error::last_os_error()); for (req,ip) in [(0x8916,[10,0,2,15]),(0x891c,[255,255,255,0])] {r[16..].fill(0);r[16..18].copy_from_slice(&2u16.to_ne_bytes());r[20..24].copy_from_slice(&ip);assert_eq!(ioctl(fd,req,r.as_mut_ptr()),0,"set ip {}",std::io::Error::last_os_error());} close(fd); } }
fn init() { m("devtmpfs","/dev","devtmpfs",0); m("proc","/proc","proc",0); m("/dev/vda","/workspace","ext4",0); m("/dev","/workspace/dev","",4096); m("proc","/workspace/proc","proc",0); fs::write("/workspace/etc/resolv.conf",b"nameserver 10.0.2.3\noptions timeout:1 attempts:1\n").unwrap(); net(); println!("INIT mounted separate /dev/vda; explicit spawn follows"); let mut cmd=Command::new("/probe"); cmd.arg("work").env_clear().env("DEMO","explicit-value").env("PATH","/bin"); unsafe {cmd.pre_exec(|| {if chroot(c("/workspace").as_ptr())!=0||chdir(c("/work").as_ptr())!=0||setgroups(0,std::ptr::null())!=0||setgid(2345)!=0||setuid(1234)!=0{return Err(std::io::Error::last_os_error())} Ok(())});} let result=cmd.status().expect("spawn"); println!("INIT child_status={result}"); let success=result.success(); println!("INIT result={}",if success {"PASS"} else {"FAIL"}); std::io::stdout().flush().unwrap(); unsafe{reboot(0x4321fedc);}; std::process::exit(if success {0}else{1}); }
fn work() { println!("WORK cwd={} env={:?} uid={} gid={}",std::env::current_dir().unwrap().display(),std::env::var("DEMO"), unsafe{getuid()},unsafe{getgid()}); assert_eq!(unsafe{getuid()},1234); assert_eq!(unsafe{getgid()},2345); assert_eq!(std::env::current_dir().unwrap().to_str().unwrap(),"/work"); assert_eq!(std::env::var("DEMO").unwrap(),"explicit-value"); assert_eq!(fs::read_to_string("/marker").unwrap(),"foreign-rootfs-marker\n"); println!("WORK foreign_marker=ok"); let status=fs::read_to_string("/proc/self/status").unwrap(); println!("WORK proc {}", status.lines().find(|x|x.starts_with("Uid:")).unwrap()); assert!(std::fs::OpenOptions::new().write(true).open("/dev/null").unwrap().write_all(b"test").is_ok()); println!("WORK dev_null=ok resolv={:?}",fs::read_to_string("/etc/resolv.conf").unwrap()); eprintln!("WORK stderr=visible"); let addr:SocketAddr="10.0.2.100:12345".parse().unwrap(); let mut s=TcpStream::connect_timeout(&addr,Duration::from_secs(3)).unwrap(); s.set_read_timeout(Some(Duration::from_secs(3))).unwrap(); s.write_all(b"guest-hello\n").unwrap(); let mut b=[0u8;11]; s.read_exact(&mut b).unwrap(); assert_eq!(&b,b"host-reply\n"); println!("WORK guestfwd={:?}",std::str::from_utf8(&b).unwrap()); }
unsafe extern "C" {fn getuid()->u32; fn getgid()->u32;}
fn host(path:&str) {let l=UnixListener::bind(path).unwrap(); println!("HOST listening"); std::io::stdout().flush().unwrap(); let (mut s,_)=l.accept().unwrap(); let mut b=[0;12]; s.read_exact(&mut b).unwrap(); assert_eq!(&b,b"guest-hello\n"); s.write_all(b"host-reply\n").unwrap(); println!("HOST received={:?}",std::str::from_utf8(&b).unwrap());}
fn main(){let a:Vec<_>=std::env::args().collect(); match a.get(1).map(String::as_str){Some("host")=>host(&a[2]),Some("work")=>work(),_=>init()}}
```

### `run.sh`

```bash
#!/usr/bin/env bash
set -euo pipefail
D=$(cd "$(dirname "$0")" && pwd)
cd "$D"
KERNEL=/tmp/nestlet-reviewfix.VwUaZlie/a/bzImage
printf '%s  %s\n' 08450c2a4dfd0fb752ad917b56d0c49b9a7f5b3ee92a614e5d3b824009cc4cba "$KERNEL" | sha256sum -c -
rustc --target x86_64-unknown-linux-musl -C opt-level=2 -o probe probe.rs
mkdir -p initroot/{dev,proc,workspace} fsroot/{dev,proc,etc,work}
cp probe initroot/init; cp probe fsroot/probe
printf 'foreign-rootfs-marker\n' > fsroot/marker
(cd initroot && find . -print0 | cpio --null -o -H newc 2>/dev/null | gzip -n > ../initramfs.gz)
rm -f workspace.ext4
truncate -s 48M workspace.ext4
mkfs.ext4 -q -F -d fsroot workspace.ext4
sha256sum probe.rs probe initramfs.gz workspace.ext4 "$KERNEL" >hashes.txt
coproc SERVER { timeout 55s ./probe host "$D/guest.sock"; }
server=$SERVER_PID
trap 'kill "$server" 2>/dev/null || true; wait "$server" 2>/dev/null || true; rm -f "$D/guest.sock"' EXIT
IFS= read -r -t 10 greeting <&"${SERVER[0]}"
printf '%s\n' "$greeting" >host.log
set +e
timeout -k 3s 45s qemu-system-x86_64 -enable-kvm -cpu host -m 256 -smp 1 -nodefaults -no-reboot -display none -serial stdio -monitor none -kernel "$KERNEL" -initrd "$D/initramfs.gz" -append 'console=ttyS0 panic=1' -drive "file=$D/workspace.ext4,if=virtio,format=raw" -netdev "user,id=n,restrict=on,guestfwd=tcp:10.0.2.100:12345-unix:$D/guest.sock" -device virtio-net-pci,netdev=n >guest.log 2>&1
q=$?
cat <&"${SERVER[0]}" >>host.log; wait "$server"; s=$?
set -e
printf 'qemu_exit=%s server_exit=%s\n' "$q" "$s" | tee result.txt
cat host.log
grep -E '^(INIT|WORK)' guest.log
[ "$q" -eq 0 ] && [ "$s" -eq 0 ] && grep -q '^INIT result=PASS' guest.log
```
