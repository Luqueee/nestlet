## 1. Guest

- [x] 1.1 Add the kernel options to the x86-64 recipe, with the build assertion
- [x] 1.2 Make the image the root of the process mount namespace
- [x] 1.3 Cover it in the real-guest CLI test
- [x] 1.4 Repin the guest assets for x86_64 and aarch64

## 2. Verify and document

- [x] 2.1 On a Linux host, with Docker 29.10.2: overlay2, a port published on `127.0.0.1`, a user network with name resolution, `docker exec`, memory, CPU and PID limits, `docker swarm init` with a replicated service, in the machine and in a `docker:dind` container
- [x] 2.2 On a Linux host: `nsenter -m` into a machine process reads a file of the image, and `/dev` stays read-only
- [x] 2.3 Run the real-guest CLI test
- [x] 2.4 On a Mac: a command starts and `nsenter -m` reads a file of the image
  - MacBook Pro, Apple M5, macOS 27.2.1, with the published 0.7.13 host in a temporary directory: `alpine` started, and `nsenter -m` from one command into another read `/etc/alpine-release`. The same command failed with 0.7.7, which lacks the change.
- [x] 2.5 Update `docs/runtime/README.md`
