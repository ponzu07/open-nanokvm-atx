FROM docker.io/library/rust:1.100-slim-trixie@sha256:ad7ede69a91f2774ba938f9beeb7971568f056854f269b7be7b27cfb4d72062e

RUN dpkg --add-architecture arm64 \
 && apt-get update \
 && apt-get install -y --no-install-recommends \
      ca-certificates curl git make patch file \
      bc bison flex gcc-aarch64-linux-gnu libc6-dev-arm64-cross libssl-dev libelf-dev \
      libopus-dev:arm64 \
      python3 edid-decode \
      mmdebstrap arch-test qemu-user debian-archive-keyring libarchive13t64 xz-utils openssh-client \
      autoconf automake cmake gengetopt libtool pkg-config \
      libevent-dev:arm64 libbsd-dev:arm64 libjpeg62-turbo-dev:arm64 libglib2.0-dev:arm64 \
      libjansson-dev:arm64 libconfig-dev:arm64 libnice-dev:arm64 libssl-dev:arm64 \
      libsrtp2-dev:arm64 libwebsockets-dev:arm64 libjson-c-dev:arm64 libuv1-dev:arm64 \
      libasound2-dev:arm64 libspeexdsp-dev:arm64 zlib1g-dev:arm64 libpython3-dev:arm64 \
 && rm -rf /var/lib/apt/lists/* \
 && rustup target add aarch64-unknown-linux-gnu aarch64-unknown-none-softfloat \
 && rustup component add clippy rustfmt

# server/とweb/のGo、Node.js、pnpm
RUN set -eu; cd /tmp; \
    get() { curl -fsSLo a "$2"; echo "$1  a" | sha${4}sum -c --quiet; mkdir -p "$3"; tar -xf a -C "$3" --strip-components=1; rm a; }; \
    get 174b28eaedab04ef98bf14ee72d24122d14f66fcde618c76028b61d9f88fff91 https://go.dev/dl/go1.27.5.linux-amd64.tar.gz /usr/local/go 256; \
    get e18f625c59096773a08eabc889e41a9b44a265478ca3ad36441b66f8216dde17 https://nodejs.org/dist/v24.24.0/node-v24.24.0-linux-x64.tar.xz /usr/local/node 256; \
    get d3f54fd81d194586d220d5aeb3989e627aa3cd0ad8a26162bae2a4a6e0a4178d5e99056d8d33f63034b0633da942c7f59f843baba3716a9837a826c9aaa01e4a https://registry.npmjs.org/pnpm/-/pnpm-10.34.10.tgz /usr/local/pnpm 512; \
    ln -s ../pnpm/bin/pnpm.cjs /usr/local/bin/pnpm
ENV PATH=/usr/local/cargo/bin:/usr/local/go/bin:/usr/local/node/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
