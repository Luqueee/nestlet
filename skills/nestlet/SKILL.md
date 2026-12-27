---
name: nestlet
description: Run a project's install and test commands in a disposable Linux virtual machine with the `nestlet` CLI. Use when the user asks to test or build the project in Nestlet, in a VM or on a clean Linux system, or to keep package installs off their computer. Not a sandbox for untrusted code.
---

# Test a project in a Nestlet machine

Create a machine, copy the project in, run it, copy the results out and remove the machine.

A machine keeps packages and build files off the user's computer. It is not a secure sandbox for code you do not trust.

The commands below are for a POSIX shell and were run on Linux with Nestlet 0.7.6.

## Check the host

```sh
nestlet --version   # cp needs 0.7.6 or later
nestlet ps          # prints a table when a host answers
```

If `nestlet ps` fails, `nestlet daemon status` (shared host) or `nestlet daemon status --user` (your user's host) says more. If Nestlet is missing, too old or has no host, tell the user. Do not install, update, start or restart it without asking: a restart stops their machines.

## Run the tests

Pick a name that no other machine has, with more than one letter (on Windows, `x:` is a drive). If your shell does not keep variables between calls, write the name out in every command.

Node, from the project directory:

```sh
name=agent-test-$(date +%s)
nestlet run --network --name "$name" node:22-alpine true
nestlet cp --exclude node_modules --exclude .git --exclude .env . "$name:/work"
nestlet exec "$name" sh -c 'cd /work && npm install'
nestlet exec "$name" sh -c 'cd /work && npm test'
```

Python, with a `requirements.txt` that includes pytest:

```sh
name=agent-test-$(date +%s)
nestlet run --network --name "$name" python:3.12-alpine true
nestlet cp --exclude .venv --exclude __pycache__ --exclude .git --exclude .env . "$name:/work"
nestlet exec "$name" sh -c 'cd /work && pip install -r requirements.txt'
nestlet exec "$name" sh -c 'cd /work && python -m pytest --junitxml=report.xml'
```

- `true` makes `run` return at once. The machine keeps running until you remove it.
- `--network` lets the install download packages. The machine can also reach the user's LAN, so leave out files with secrets: add an `--exclude` for each.
- `exec` starts in `/` and has no option for a directory or environment variables. Put `cd` and `export` inside `sh -c`.
- Use the image that matches the project's runtime version.

After you change a file, copy it again (`nestlet cp src/app.js "$name:/work/src/app.js"`) and rerun the tests.

## Get results back

`cp` also copies from the machine. After the pytest command above:

```sh
nestlet cp "$name:/work/report.xml" ./report.xml
```

It overwrites local files, so copy only the files you need. Do not copy `/work` back over the project.

## Clean up

Always, also when a step failed:

```sh
nestlet rm -f "$name"
```

Remove only machines you created. `nestlet ps` also lists the user's machines.

## Reuse dependencies

A snapshot saves the machine's disk. Take one after the install and before you remove the machine:

```sh
nestlet snapshot "$name" agent-test-deps
```

Later, start from it. For a Node project:

```sh
name=agent-test-$(date +%s)
nestlet run --snapshot agent-test-deps --name "$name" true
nestlet exec "$name" sh -c 'find /work -mindepth 1 -maxdepth 1 ! -name node_modules -exec rm -rf {} +'
nestlet cp --exclude node_modules --exclude .git --exclude .env . "$name:/work"
nestlet exec "$name" sh -c 'cd /work && npm test'
nestlet rm -f "$name"
```

The `find` removes the old source so deleted files do not survive. For Python the packages are outside `/work`, so `rm -rf /work` is enough. If dependencies changed, add `--network` to `run` and install again.

The snapshot stays until you remove it. Remove it when the task ends, unless the user wants to keep it:

```sh
nestlet snapshots          # list
nestlet snapshots rm agent-test-deps
```

## Read exit codes

`exec` and `run` return the command's exit code: a failing test gives a nonzero code, and a process killed with `SIGKILL` gives 137.

Exit code 1 with a line that starts with `nestlet:` means Nestlet itself failed, for example `nestlet: no such machine: NAME`. A command that does not exist gives `nestlet: the guest rejected the process: its user, directory or environment`, not 127.

## Limits

- `cp` needs `sh` and `tar` in the image.
- Always give `run` a command. A bare `nestlet run` opens an Alpine shell, and `run IMAGE` runs the image's own command.
- Each `exec` has its own `/dev/shm`: two commands in one machine do not share it.
- Hosts up to 0.7.6 have no `/proc/meminfo`, `/dev/shm`, `/dev/fd` or `/dev/pts` inside `exec`, so `free` and Python `multiprocessing` fail there.
- The CLI has no option for memory or CPUs. On the test host a machine had 468 MiB of RAM; `nestlet ps` shows the figure.
- The CLI publishes no ports. Test a server from inside the machine.
