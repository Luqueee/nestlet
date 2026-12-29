// Runs inside the pinned builder image. /in is read-only and /out holds the resulting assets.
import { spawn, spawnSync } from 'node:child_process';
import { createWriteStream, existsSync, writeFileSync } from 'node:fs';
import { pipeline } from 'node:stream/promises';

Object.assign(process.env, {
  DEBIAN_FRONTEND: 'noninteractive', LC_ALL: 'C', TZ: 'UTC', SOURCE_DATE_EPOCH: '1765756800',
  KBUILD_BUILD_TIMESTAMP: 'Mon Dec 15 00:00:00 UTC 2025',
  KBUILD_BUILD_USER: 'nestlet', KBUILD_BUILD_HOST: 'fixture', KBUILD_BUILD_VERSION: '1',
});

function run(args: string[], options: { cwd?: string; quiet?: boolean; capture?: boolean } = {}): string {
  const result = spawnSync(args[0]!, args.slice(1), {
    cwd: options.cwd,
    encoding: 'utf8',
    stdio: options.capture ? 'pipe' : ['inherit', options.quiet ? 'ignore' : 'inherit', 'inherit'],
  });
  if (result.error || result.status !== 0) {
    throw new Error(`${args[0]} failed: ${result.error?.message ?? result.status}\n${result.stderr ?? ''}`);
  }
  return options.capture ? (result.stdout + result.stderr).trimEnd() : '';
}

const required = (name: string): string => {
  const value = process.env[name];
  if (!value) throw new Error(`${name} is required`);
  return value;
};
const arm = required('ARCH') === 'aarch64';
const cross = arm ? 'aarch64-linux-gnu-' : '';
const kernel = `/tmp/k/linux-${required('KERNEL_VERSION')}`;
const config = `${kernel}/.config`;
const docker = [
  // Namespaces, seccomp and the cgroup v2 controllers with their BPF device filter.
  'NAMESPACES UTS_NS IPC_NS PID_NS NET_NS USER_NS KEYS POSIX_MQUEUE SECCOMP SECCOMP_FILTER',
  'CGROUPS MEMCG BLK_CGROUP BLK_DEV_THROTTLING CGROUP_SCHED FAIR_GROUP_SCHED CFS_BANDWIDTH CGROUP_PIDS',
  'CGROUP_FREEZER CPUSETS CGROUP_DEVICE CGROUP_CPUACCT CGROUP_BPF BPF_SYSCALL BPF_JIT',
  // overlay2 storage.
  'OVERLAY_FS EXT4_FS_POSIX_ACL EXT4_FS_SECURITY',
  // Bridge and overlay networks.
  'BRIDGE VETH TUN VXLAN VLAN_8021Q BRIDGE_VLAN_FILTERING BRIDGE_NETFILTER',
  // iptables (legacy and nft) with NAT, and nftables.
  'NETFILTER NETFILTER_ADVANCED NF_CONNTRACK NF_NAT',
  'NF_TABLES NF_TABLES_INET NF_TABLES_NETDEV NFT_CT NFT_MASQ NFT_NAT NFT_REDIR NFT_REJECT NFT_NUMGEN',
  'NFT_FIB_INET NFT_FIB_IPV4 NFT_FIB_IPV6 NFT_FWD_NETDEV NFT_COMPAT',
  'IP_NF_IPTABLES IP_NF_FILTER IP_NF_MANGLE IP_NF_RAW IP_NF_NAT IP_NF_TARGET_MASQUERADE IP_NF_TARGET_REDIRECT',
  'IP6_NF_IPTABLES IP6_NF_FILTER IP6_NF_MANGLE IP6_NF_RAW IP6_NF_NAT IP6_NF_TARGET_MASQUERADE',
  'NETFILTER_XT_MATCH_ADDRTYPE NETFILTER_XT_MATCH_CONNTRACK NETFILTER_XT_MATCH_IPVS NETFILTER_XT_MARK',
  'NETFILTER_XT_MATCH_U32 NETFILTER_XT_MATCH_BPF NETFILTER_XT_MATCH_COMMENT NETFILTER_XT_MATCH_MULTIPORT',
  'NETFILTER_XT_TARGET_REDIRECT NETFILTER_XT_TARGET_MASQUERADE NET_CLS_CGROUP CGROUP_NET_PRIO',
  // Swarm's service load balancing.
  'IP_VS IP_VS_NFCT IP_VS_PROTO_TCP IP_VS_PROTO_UDP IP_VS_RR',
].join(' ');
// Off on x86-64 only: drivers of hardware that no machine has, whose probes slow the boot, debugging
// aids, and the compression that LZ4 replaces.
const unused = [
  'ATA SCSI ISO9660_FS MD_AUTODETECT',
  'USB_SUPPORT PCCARD I2C HID_SUPPORT INPUT_KEYBOARD INPUT_MOUSE INPUT_JOYSTICK INPUT_TABLET',
  'INPUT_TOUCHSCREEN INPUT_MISC SERIO',
  'SOUND DRM AGP',
  'WLAN WIRELESS ETHERNET NETCONSOLE',
  'HIBERNATION SUSPEND ACPI_AC ACPI_BATTERY ACPI_FAN ACPI_THERMAL ACPI_DOCK IOMMU_SUPPORT',
  'X86_PLATFORM_DEVICES MACINTOSH_DRIVERS NEW_LEDS WATCHDOG HWMON SERIAL_NONSTANDARD',
  'DEBUG_WX BLK_DEV_IO_TRACE DEBUG_BOOT_PARAMS PROVIDE_OHCI1394_DMA_INIT EARLY_PRINTK_DBGP',
  'KERNEL_GZIP',
].join(' ');
const removed = arm ? [] : unused.split(' ');
const options = [
  'BLK_DEV_INITRD', 'DEVTMPFS', 'SYSFS', 'PCI', 'VIRTIO', 'VIRTIO_PCI',
  'VIRTIO_CONSOLE', 'VIRTIO_BLK', 'FUSE_FS', 'VIRTIO_FS',
  // On in x86_64_defconfig; the arm64 one lacks some or has them as modules.
  ...(arm ? ['PCI_HOST_GENERIC', 'CONNECTOR', 'PROC_EVENTS', 'INET', 'VIRTIO_NET', 'HW_RANDOM_VIRTIO'] : []),
  // What Docker Engine and its Swarm mode need in an image machine (moby's contrib/check-config.sh), on
  // x86-64 only. Some are on in x86_64_defconfig; listed so that a kernel update cannot drop them.
  ...(arm ? [] : docker.split(/\s+/)),
  // Programs in a guest can use these, but they would follow ETHERNET and DRM off. Without DRM,
  // KCMP can only be set with EXPERT, which changes no other feature.
  ...(arm ? [] : ['PTP_1588_CLOCK', 'PTP_1588_CLOCK_KVM', 'EXPERT', 'KCMP', 'KERNEL_LZ4']),
];

// The image has no arm64 compiler. It comes from a dated archive, because another one changes the kernel's bytes.
if (arm) {
  run(['sh', '-c', 'rm -rf /etc/apt/sources.list.d/*']);
  writeFileSync('/etc/apt/sources.list', ['resolute', 'resolute-updates', 'resolute-security'].map((suite) =>
    `deb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] https://snapshot.ubuntu.com/ubuntu/20261220T000000Z ${suite} main universe\n`).join(''));
}
// The dated archive drops connections. Without the error mode, `update` succeeds with an index missing.
const apt = ['apt-get', '-qq', '-o', 'Acquire::Retries=8', '-o', 'APT::Update::Error-Mode=any'];
run([...apt, 'update'], { quiet: true });
run([...apt, 'install', '-y', '--no-install-recommends', 'flex', 'bison', 'bc', 'libelf-dev', 'cpio', ...(arm ? ['gcc-aarch64-linux-gnu'] : ['qemu-utils', 'lz4'])], { quiet: true });
// build.ts mounts a kernel here when it reuses one of the same recipe.
if (existsSync('/in/kernel')) {
  run(['cp', '/in/kernel/kernel', '/in/kernel/kernel.config', '/out/']);
} else {
  run(['mkdir', '-p', '/tmp/k']);
  run(['tar', '-xJf', '/in/linux.tar.xz', '-C', '/tmp/k']);
  const make = ['make', '-C', kernel, '-s', ...(arm ? ['ARCH=arm64', `CROSS_COMPILE=${cross}`] : [])];
  run([...make, arm ? 'defconfig' : 'x86_64_defconfig']);
  run([`${kernel}/scripts/config`, '--file', config, ...options.flatMap((name) => ['-e', name]),
  ...removed.flatMap((name) => ['-d', name]),
    '-d', 'MODULES', '-d', 'DEBUG_INFO', '-d', 'SYSTEM_TRUSTED_KEYS',
    '--set-str', 'SYSTEM_TRUSTED_KEYS', '', '--set-str', 'SYSTEM_REVOCATION_KEYS', '']);
  run([...make, 'olddefconfig']);
  for (const name of options) run(['grep', '-qx', `CONFIG_${name}=y`, config]);
  // `grep` prints the option that is still on.
  for (const name of removed) run(['sh', '-c', `! grep '^CONFIG_${name}=' ${config}`]);
  run([...make, `-j${run(['nproc'], { capture: true })}`, arm ? 'Image' : 'bzImage']);
  run(['cp', `${kernel}/arch/${arm ? 'arm64/boot/Image' : 'x86/boot/bzImage'}`, '/out/kernel']);
  run(['cp', config, '/out/kernel.config']);
}

run(['cp', '-a', '/in/root', '/tmp/root']);
run(['mkdir', '-p', '/tmp/root/dev', '/tmp/root/sys', '/tmp/root/etc']);
run(['chmod', '0755', '/tmp/root', '/tmp/root/dev', '/tmp/root/sys', '/tmp/root/etc']);
run(['find', '/tmp/root', '-exec', 'touch', '-h', '-d', `@${required('SOURCE_DATE_EPOCH')}`, '{}', '+']);
const find = spawn('find', ['.'], { cwd: '/tmp/root', stdio: ['ignore', 'pipe', 'inherit'] });
const sort = spawn('sort', [], { stdio: ['pipe', 'pipe', 'inherit'] });
const cpio = spawn('cpio', ['--quiet', '--reproducible', '--owner=0:0', '-o', '-H', 'newc'], { cwd: '/tmp/root', stdio: ['pipe', 'pipe', 'inherit'] });
const gzip = spawn('gzip', ['-n'], { stdio: ['pipe', 'pipe', 'inherit'] });
const processes = [find, sort, cpio, gzip];
try {
  await Promise.all([
    pipeline(find.stdout, sort.stdin),
    pipeline(sort.stdout, cpio.stdin),
    pipeline(cpio.stdout, gzip.stdin),
    pipeline(gzip.stdout, createWriteStream('/out/initramfs.cpio.gz')),
    ...processes.map((child) => new Promise<void>((resolve, reject) => {
      child.once('error', reject);
      child.once('exit', (code, signal) =>
        code === 0 ? resolve() : reject(new Error(`${child.spawnfile} failed: ${signal ?? code}`)));
    })),
  ]);
} catch (error) {
  for (const child of processes) child.kill();
  throw error;
}

const uuid = '6e657374-6c65-4000-8000-000000000001';
const blank = arm ? '/out/blank.raw' : '/tmp/blank.raw';
if (arm) run(['truncate', '-s', '16M', '/out/boot.raw']);
else run(['qemu-img', 'create', '-q', '-f', 'qcow2', '-o', 'compat=1.1,lazy_refcounts=off', '/out/boot.qcow2', '16M']);
run(['truncate', '-s', `${required('BLANK_MIB')}M`, blank]);
process.env.E2FSPROGS_FAKE_TIME = required('SOURCE_DATE_EPOCH');
run(['mke2fs', '-q', '-F', '-t', 'ext4', '-U', uuid, '-E', `hash_seed=${uuid},root_owner=0:0,lazy_itable_init=1,lazy_journal_init=1`, blank]);
if (!arm) run(['qemu-img', 'convert', '-f', 'raw', '-O', 'qcow2', '-o', 'compat=1.1,lazy_refcounts=off', blank, '/out/blank.qcow2']);

// qboot, with the flags of its meson.build. x86-64 only.
if (!arm) {
  run(['mkdir', '/tmp/qboot']);
  run(['tar', '-xzf', '/in/qboot.tar.gz', '-C', '/tmp/qboot', '--strip-components=1']);
  run([
    'gcc', '-O2', '-w', '-std=gnu11', '-m32', '-march=i386', '-mregparm=3', '-fno-stack-protector',
    '-fno-delete-null-pointer-checks', '-ffreestanding', '-mstringop-strategy=rep_byte', '-minline-all-stringops',
    '-fno-pic', '-fcf-protection=none', '-Iinclude', '-nostdlib', '-no-pie', '-Wl,--build-id=none', '-Wl,-Tflat.lds',
    'code16.c', 'code32seg.c', 'cstart.S', 'entry.S', 'fw_cfg.c', 'hwsetup.c', 'linuxboot.c', 'main.c', 'malloc.c',
    'mptable.c', 'pci.c', 'printf.c', 'string.c', 'smbios.c', 'tables.c', '-o', '/tmp/qboot.elf',
  ], { cwd: '/tmp/qboot' });
  run(['objcopy', '-O', 'binary', '/tmp/qboot.elf', '/out/qboot.rom']);
  // objcopy gives it the mode of the ELF file, which is executable.
  run(['chmod', '644', '/out/qboot.rom']);
}

const versions = [`builder image: ${required('BUILDER')}`];
for (const command of [[`${cross}gcc`, '--version'], [`${cross}ld`, '--version'], ['make', '--version'], ['cpio', '--version'], ['gzip', '--version'], ...(arm ? [] : [['lz4', '--version'], ['qemu-img', '--version']]), ['mke2fs', '-V']]) {
  versions.push(run(command, { capture: true }).split('\n')[0]!);
}
writeFileSync('/out/tool-versions.txt', `${versions.join('\n')}\n`);
run(['chown', '-R', `${required('HOST_UID')}:${required('HOST_GID')}`, '/out']);
