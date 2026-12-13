# Builder for the Linux aarch64 guest fixture. It is built once with network access;
# every fixture build then runs in the resulting image with --network none.
#
# The base image is fixed by digest, the Debian packages come from a dated
# snapshot of the archive, and the Rust and protoc distributions are fixed by
# SHA-256. These pins select bytes; they are not an audit of them.
FROM debian@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e

ENV DEBIAN_FRONTEND=noninteractive LC_ALL=C
RUN rm -f /etc/apt/sources.list.d/debian.sources \
 && printf '%s\n' \
      'deb [check-valid-until=no] http://snapshot.debian.org/archive/debian/20261201T000000Z bookworm main' \
      'deb [check-valid-until=no] http://snapshot.debian.org/archive/debian/20261201T000000Z bookworm-updates main' \
      'deb [check-valid-until=no] http://snapshot.debian.org/archive/debian-security/20261201T000000Z bookworm-security main' \
      > /etc/apt/sources.list \
 && apt-get -o Acquire::Check-Valid-Until=false update \
 && apt-get install -y --no-install-recommends \
      bc bison build-essential ca-certificates cpio curl e2fsprogs flex gcc-aarch64-linux-gnu \
      gnupg-utils gpgv jq libc6-dev-arm64-cross libelf-dev libssl-dev perl python3 qemu-system-arm \
      qemu-utils unzip xz-utils \
 && rm -rf /var/lib/apt/lists/*

RUN set -eu; \
    cd /tmp; \
    curl -fsSLO https://static.rust-lang.org/dist/rust-1.99.1-x86_64-unknown-linux-gnu.tar.xz; \
    curl -fsSLO https://static.rust-lang.org/dist/rust-std-1.99.1-aarch64-unknown-linux-gnu.tar.xz; \
    curl -fsSLO https://github.com/protocolbuffers/protobuf/releases/download/v36.2/protoc-36.2-linux-x86_64.zip; \
    printf '%s  %s\n' \
      231fcae47ee950621374725b5fc3b5441d2fbda2955ac45dd7dc816d8876cfe7 rust-1.99.1-x86_64-unknown-linux-gnu.tar.xz \
      e25668477083d6a9ddb87b9beb9c00742225f38233ccb4bfba3afa7a07427f52 rust-std-1.99.1-aarch64-unknown-linux-gnu.tar.xz \
      121f6c7afe1d4d0e3ea6aab9432038599250134cbf4474cb1167d2c7decd4278 protoc-36.2-linux-x86_64.zip \
      | sha256sum -c -; \
    tar -xf rust-1.99.1-x86_64-unknown-linux-gnu.tar.xz; \
    rust-1.99.1-x86_64-unknown-linux-gnu/install.sh --prefix=/opt/rust --without=rust-docs --disable-ldconfig; \
    tar -xf rust-std-1.99.1-aarch64-unknown-linux-gnu.tar.xz; \
    rust-std-1.99.1-aarch64-unknown-linux-gnu/install.sh --prefix=/opt/rust --disable-ldconfig; \
    unzip -q protoc-36.2-linux-x86_64.zip -d /opt/protoc; \
    rm -rf /tmp/*

ENV PATH=/opt/rust/bin:/opt/protoc/bin:/usr/sbin:/usr/bin:/sbin:/bin PROTOC=/opt/protoc/bin/protoc
