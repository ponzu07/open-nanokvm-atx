FROM docker.io/library/rust:1.100-trixie@sha256:d8efef4176c256ac3b3a94cb964ce570e37906df5a818b4e8a0993a886b5932f

RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      bc bison flex gcc-aarch64-linux-gnu libc6-dev-arm64-cross \
 && rm -rf /var/lib/apt/lists/* \
 && rustup target add aarch64-unknown-linux-gnu aarch64-unknown-none-softfloat
