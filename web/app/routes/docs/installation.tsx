import { CodeBlock } from "../../features/docs/code";
import { docMeta } from "../../features/docs/nav";
import { Checklist, Lesson, Note, PageHeader } from "../../features/docs/parts";

export const meta = () => docMeta("/docs/installation");

export default function Installation() {
  return (
    <>
      <PageHeader title="Installation">
        Install the <code>nestlet</code> CLI and its host on Linux x86-64, on an{" "}
        <a href="#macos">Apple Silicon Mac</a> or on <a href="#windows">Windows</a>. On Linux, run{" "}
        <code>nestlet daemon install</code> for a system host or{" "}
        <code>nestlet daemon install --user</code> for a user host. System installation verifies the
        release and requests sudo; it does not require GitHub CLI. Only run it if you trust the
        installed CLI, which controls the commands sent to sudo.
      </PageHeader>
      <Lesson
        aside={
          <>
            <Checklist
              title="Requirements on Linux"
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
            <Checklist
              title="Requirements on macOS"
              items={[
                "A Mac with Apple Silicon",
                "macOS 27.2.1 is the version tested, on an Apple M5",
                "Nestlet 0.7.3 or later",
              ]}
            />
            <Checklist
              title="Requirements on Windows"
              items={[
                "Windows x86-64. Tested on Windows Server 2025 build 26100 in a virtual machine only; Windows 11 and physical computers are not tested",
                "The Windows Hypervisor Platform turned on",
                "Nestlet 0.7.4 or later",
              ]}
            />
            <Note title="No systemd?">
              Run <code>nestlet daemon install --user --no-units</code>, then keep{" "}
              <code>nestletd</code> running in a terminal while you use the CLI.
            </Note>
            <Note title="After logout">
              The user service stops when you log out.{" "}
              <code>nestlet daemon install --user --linger</code> keeps it running.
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
          The installer downloads <code>nestlet</code> and <code>nestletd</code> from the latest
          release into <code>~/.local/bin</code>. It checks the archive against the release's
          SHA-256 and installs nothing if it doesn't match or completion generation fails. On macOS
          the files go into <code>~/.local/share/nestlet/versions/</code>, with links in{" "}
          <code>~/.local/bin</code>.
        </p>
        <CodeBlock
          lang="Shell"
          label="Terminal"
          code="$ curl -fsSL https://github.com/tinfra-dev/nestlet/releases/latest/download/install.sh | sh"
        />
        <p>
          If <code>~/.local/bin</code> is not on your PATH, the installer prints a warning with the{" "}
          <code>export</code> line to add to your shell profile.
        </p>
        <p>
          The installer configures completion for Bash, Zsh and Fish found on PATH. Open a new shell
          session to use it. Bash and Zsh scripts go under{" "}
          <code>${"{XDG_DATA_HOME:-~/.local/share}"}/nestlet</code>, with entries in{" "}
          <code>~/.bashrc</code> and <code>${"{ZDOTDIR:-$HOME}"}/.zshrc</code>. Fish uses{" "}
          <code>${"{XDG_CONFIG_HOME:-~/.config}"}/fish/completions/nestlet.fish</code>. Shells
          configured not to read their usual startup files need manual configuration.
        </p>
        <p>For a source build, or to activate completion in the current shell, run:</p>
        <CodeBlock
          lang="Shell"
          label="Terminal"
          code={`# Bash
source <(nestlet completion bash)
# Zsh
autoload -Uz compinit && compinit
source <(nestlet completion zsh)
# Fish
nestlet completion fish | source`}
        />
        <p>Add the matching command to your shell's startup file for future sessions.</p>

        <h2>Optional: check who built the release</h2>
        <p>
          The SHA-256 check catches a damaged download. To also confirm that GitHub Actions built
          the release from the Nestlet repository, check its build provenance, signed with Sigstore.
          The installer deletes the archive it downloads, so fetch it again and verify it with the
          GitHub CLI, signed in. Enter the version printed by the installer. On macOS the file name
          ends in <code>-aarch64-macos.tar.gz</code>:
        </p>
        <CodeBlock
          lang="Shell"
          label="Terminal"
          code={`$ read -r version
$ f="nestlet-\${version}-x86_64-linux-musl.tar.gz"
$ curl -fsSLO "https://github.com/tinfra-dev/nestlet/releases/download/v\${version}/$f"
$ gh attestation verify "$f" --repo Luqueee/nestlet`}
        />
        <p>
          Releases up to 0.7.9 are signed under the repository's previous owner. For later ones, use{' '}
          <code>--repo tinfra-dev/nestlet</code>.
        </p>
        <p>
          <code>gh</code> exits with a nonzero status if the archive has no valid provenance from
          that repository.
        </p>

        <h2>Set up the host on Linux</h2>
        <p>
          Run <code>nestlet daemon install --user</code> as your normal user; it doesn't use sudo.
          It checks KVM, QEMU, the OVMF firmware, mkfs.ext4 and passt, downloads the guest kernel
          and disks (about 16 MB) into <code>~/.local/share/nestlet/guest/</code>, and installs a
          systemd user service for the host. From then on, systemd starts the host the first time
          you run a command.
        </p>
        <CodeBlock lang="Shell" label="Terminal" code="$ nestlet daemon install --user" />
        <p>
          When a check fails, the command prints a <code>missing</code> line with the package for
          your distribution and exits with status 1. Without OVMF, for example:{" "}
          <code>
            missing OVMF firmware not found: install the `edk2-ovmf` (Arch, Fedora) or `ovmf`
            (Debian, Ubuntu) package; …
          </code>
          .
        </p>
        <p>
          Install the package and run the command again. It skips what is already in place, so you
          can run it as often as you need.
        </p>
        <p>
          If the <code>/dev/kvm</code> check fails, add yourself to the <code>kvm</code> group with{" "}
          <code>sudo usermod -aG kvm $USER</code>, then log out and back in.
        </p>

        <h2 id="macos">Set up the host on macOS</h2>
        <p>
          Run <code>nestlet daemon install</code> as your normal user. It checks the guest files,
          which came with the programs, and registers a launch agent that starts the host now and at
          each login. It prints the path of the host's socket, which the SDKs read from{" "}
          <code>NESTLET_SOCKET</code>.
        </p>
        <CodeBlock
          lang="Shell"
          label="Terminal"
          code={`$ nestlet daemon install
nestlet daemon install (nestlet 0.7.3)
ok       program and guest files verified
ok       host running, and at each login: /Users/you/Library/LaunchAgents/dev.nestlet.nestletd.plist
ok       socket, NESTLET_SOCKET for the SDKs: /Users/you/.local/state/nestlet/run/host.sock
nestlet daemon install done: \`nestlet run -it alpine /bin/sh\``}
        />
        <p>
          Machines on a Mac run ARM64 images only. Shared directories, snapshots and forks are not
          available: the host refuses them by name. The{" "}
          <a href="https://github.com/tinfra-dev/nestlet/blob/main/docs/runtime/README.md#macos-host">
            macOS host reference
          </a>{" "}
          lists every difference.
        </p>

        <h2 id="windows">Set up the host on Windows</h2>
        <p>In PowerShell, install Nestlet:</p>
        <CodeBlock
          lang="PowerShell"
          label="PowerShell"
          code={`powershell -c "irm https://github.com/tinfra-dev/nestlet/releases/latest/download/install.ps1 | iex"`}
        />
        <p>
          Open a new terminal, so that <code>nestlet</code> is on your PATH, and set up the host:
        </p>
        <CodeBlock lang="PowerShell" label="PowerShell" code="nestlet daemon install" />
        <p>
          The installer puts the programs, QEMU and the guest files in{" "}
          <code>%LOCALAPPDATA%\nestlet</code> and adds <code>nestlet</code> to your PATH.{" "}
          <code>nestlet daemon install</code> starts the host, sets it to start at each sign-in and
          prints its pipe, which the TypeScript SDK reads from <code>NESTLET_SOCKET</code>. Neither
          needs administrator permission.
        </p>
        <p>
          Turning on the Windows Hypervisor Platform does. When it is off, the command fails with:{" "}
          <code>
            the Windows Hypervisor Platform is not enabled: run `Enable-WindowsOptionalFeature
            -Online -FeatureName HypervisorPlatform` in PowerShell as administrator, then restart
            Windows; if it is enabled already, turn on virtualization in the firmware settings
          </code>
        </p>
        <p>
          Shared directories, memory snapshots, system disks, <code>build</code> and bridges are not
          available, and neither are the Go and Python SDKs. The{" "}
          <a href="https://github.com/tinfra-dev/nestlet/blob/main/docs/runtime/README.md#windows-host">
            Windows host reference
          </a>{" "}
          lists every difference.
        </p>

        <h2 id="update-macos-windows">Update on macOS and Windows</h2>
        <p>
          If you used the installer, <code>nestlet update</code> installs a newer signed release and
          updates a host you had set up. It asks before it stops running machines, and leaves a
          stopped host stopped. <code>--channel stable|dev</code> picks the channel.{" "}
          <code>--branch</code> is Linux only.
        </p>
        <p>
          Version 0.7.4 and earlier do not have the command on these systems. Run the installer once
          more, then <code>nestlet daemon install</code>. This stops running machines.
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
          with it. Install the <code>passt</code> package from your distribution; the installation
          prints an <code>ok</code> line for it, or a <code>warning</code> if it is missing. On
          macOS and Windows the installed files include a program for this, <code>nestlet-net</code>
          .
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
          <code>10.0.2.3</code> is the DNS server that passt or <code>nestlet-net</code> provides
          inside the machine. Without <code>--network</code>, the same command fails with{" "}
          <code>Connection refused</code>. If a Linux host has no passt, it refuses to start the
          machine.
        </p>
        <p>
          A machine with network access can't reach services that listen only on your computer's{" "}
          <code>127.0.0.1</code>. It can reach your local network, including your computer's own
          address on it, and so can any code you run in it. Only give it to workloads you trust. To
          forbid networking on a host, set <code>"nat": false</code> in{" "}
          <code>~/.config/nestlet/host.json</code>, or <code>%LOCALAPPDATA%\nestlet\host.json</code>{" "}
          on Windows.
        </p>

        <h2>Copy files in and out</h2>
        <p>
          <code>nestlet cp</code> copies a file or a directory between your computer and a running
          machine. Write the side in the machine as <code>MACHINE:PATH</code>, with an absolute
          path. Start a machine, send it the current directory without <code>node_modules</code>,
          then bring the directory back under a new name:
        </p>
        <CodeBlock
          lang="Shell"
          label="Terminal"
          code={`$ nestlet run --name box alpine true
$ nestlet cp --exclude node_modules . box:/app
$ nestlet cp box:/app ./app-from-box`}
        />
        <p>
          The first line prints how to enter or remove the machine; the copies print nothing when
          they succeed. If the destination is a directory, the copy goes inside it under the source
          name. Otherwise it takes the destination name. A source of <code>.</code> or ending in{" "}
          <code>/.</code> copies what the directory holds. Symbolic links are copied as links, and
          existing files are overwritten. The image needs <code>sh</code> and <code>tar</code>.
          Remove the machine with <code>nestlet rm -f box</code>.
        </p>
      </Lesson>
    </>
  );
}
