import { CodeBlock } from "../../features/docs/code";
import { docMeta } from "../../features/docs/nav";
import { Checklist, Lesson, Note, PageHeader } from "../../features/docs/parts";

export const meta = () => docMeta("/docs/installation");

export default function Installation() {
  return (
    <>
      <PageHeader title="Installation">
        Install the <code>nestlet</code> CLI and its host on Linux x86-64, then run{" "}
        <code>nestlet setup</code> to check your system and download the guest kernel. You don't
        need a configuration file.
      </PageHeader>
      <Lesson
        aside={
          <>
            <Checklist
              title="Requirements"
              items={[
                <>
                  Linux x86-64 with read and write access to <code>/dev/kvm</code>
                </>,
                "QEMU, qemu-img and OVMF firmware",
                "mkfs.ext4, from e2fsprogs",
                "A systemd user session",
                "passt, for machines with network access",
              ]}
            />
            <Note title="No systemd?">
              Run <code>nestlet setup --no-units</code>, then keep <code>nestlet-host</code> running
              in a terminal while you use the CLI.
            </Note>
            <Note title="After logout">
              The user service stops when you log out. <code>nestlet setup --linger</code> keeps it
              running.
            </Note>
            <Note title="Build from source">
              Run <code>cargo build --locked -p nestlet-runtime --bins</code> in the repository and
              put both binaries on your PATH.
            </Note>
          </>
        }
      >
        <h2>Install the binaries</h2>
        <p>
          The installer downloads <code>nestlet</code> and <code>nestlet-host</code> from the latest
          release into <code>~/.local/bin</code>. It checks each file against the release's SHA-256
          and installs nothing if they don't match.
        </p>
        <CodeBlock
          lang="Shell"
          label="Terminal"
          code={`$ curl -fsSL https://github.com/Luqueee/nestlet/releases/latest/download/install.sh | sh
downloading nestlet 0.3.0
installed nestlet and nestlet-host in /home/you/.local/bin
run: nestlet setup`}
        />
        <p>
          If <code>~/.local/bin</code> is not on your PATH, the installer prints a warning with the{" "}
          <code>export</code> line to add to your shell profile.
        </p>

        <h2>Optional: check who built the release</h2>
        <p>
          The SHA-256 check catches a damaged download. To also confirm that GitHub Actions built
          the release from the Nestlet repository, check its build provenance, signed with Sigstore.
          Releases from 0.2.4 on have it. The installer deletes the archive it downloads, so fetch
          it again and verify it with the GitHub CLI, signed in:
        </p>
        <CodeBlock
          lang="Shell"
          label="Terminal"
          code={`$ f=nestlet-0.2.4-x86_64-linux-musl.tar.gz
$ curl -fsSLO https://github.com/Luqueee/nestlet/releases/download/v0.2.4/$f
$ gh attestation verify $f --repo Luqueee/nestlet`}
        />
        <p>
          Replace both <code>0.2.4</code> with the version the installer printed. <code>gh</code>{" "}
          exits with a nonzero status if the archive has no valid provenance from that repository.
        </p>

        <h2>Set up the host</h2>
        <p>
          Run setup as your normal user; it doesn't use sudo. It checks KVM, QEMU, the OVMF
          firmware, mkfs.ext4 and passt, downloads the guest kernel and disks (about 16 MB) into{" "}
          <code>~/.local/share/nestlet/guest/</code>, and installs a systemd user service for the
          host. From then on, systemd starts the host the first time you run a command.
        </p>
        <CodeBlock
          lang="Shell"
          label="Terminal"
          code={`$ nestlet setup
nestlet setup (nestlet 0.3.0)
ok       /dev/kvm is readable and writable
ok       OVMF firmware: /usr/share/edk2/x64/OVMF_CODE.4m.fd
ok       qemu-system-x86_64: /usr/bin/qemu-system-x86_64
ok       qemu-img: /usr/bin/qemu-img
ok       mkfs.ext4: /usr/bin/mkfs.ext4
ok       passt: /usr/bin/passt
downloading kernel (13394944 bytes)
…
ok       guest assets installed and verified: /home/you/.local/share/nestlet/guest/0.3.0
…
nestlet setup done: \`nestlet run -it alpine /bin/sh\``}
        />
        <p>
          The last line means every check passed; it also suggests a command to try. When a check
          fails, setup prints a <code>missing</code> line with the package for your distribution and
          exits with status 1. Without OVMF, for example:{" "}
          <code>
            missing OVMF firmware not found: install the `edk2-ovmf` (Arch, Fedora) or `ovmf`
            (Debian, Ubuntu) package; …
          </code>
          .
        </p>
        <p>
          Install the package and run setup again. Setup skips what is already in place, so you can
          run it as often as you need.
        </p>
        <p>
          If the <code>/dev/kvm</code> check fails, add yourself to the <code>kvm</code> group with{" "}
          <code>sudo usermod -aG kvm $USER</code>, then log out and back in.
        </p>

        <h2>Run a command</h2>
        <p>
          Start a machine from the Alpine image and print its kernel name. The first run pulls
          Alpine from Docker Hub; later runs use the local copy.
        </p>
        <CodeBlock lang="Shell" label="Terminal" code={"$ nestlet run alpine uname -s\nLinux"} />

        <h2>Give a machine network access</h2>
        <p>
          Machines start offline. <code>--network</code> connects one to the internet through{" "}
          <a href="https://passt.top/">passt</a>, which the host starts for that machine and stops
          with it. Install the <code>passt</code> package from your distribution; setup prints an{" "}
          <code>ok</code> line for it, or a <code>warning</code> if it is missing.
        </p>
        <p>Check that a machine can resolve names:</p>
        <CodeBlock
          lang="Shell"
          label="Terminal"
          code={`$ nestlet run --network alpine nslookup example.com
Server:		10.0.2.3
Address:	10.0.2.3:53

Non-authoritative answer:
Name:	example.com
Address: 104.20.23.154
…`}
        />
        <p>
          <code>10.0.2.3</code> is the DNS server that passt provides inside the machine. Without{" "}
          <code>--network</code>, the same command fails with <code>Connection refused</code>. If
          passt is missing, it fails with{" "}
          <code>host did not acknowledge networking; update the host and retry</code>; installing
          passt fixes it.
        </p>
        <p>
          A machine with network access can't reach services that listen only on your computer's{" "}
          <code>127.0.0.1</code>. It can reach your local network, including your computer's own
          address on it, and so can any code you run in it. Only give it to workloads you trust. To
          forbid networking on a host, set <code>"nat": false</code> in{" "}
          <code>~/.config/nestlet/host.json</code>.
        </p>
      </Lesson>
    </>
  );
}
