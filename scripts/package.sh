#!/bin/sh
# Builds the test package target/dist/talkfast-<version>-x86_64.tar.gz in an Ubuntu 24.04
# container, so it runs on Ubuntu 24.04 and newer (glibc 2.39, GTK 4.14, libadwaita 1.5).
# Needs docker. Cargo's download cache stays in a docker volume between runs.
set -eu
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)
name=talkfast-$version-x86_64
image=talkfast-build:ubuntu24.04

docker build -q -t "$image" - <<'DOCKERFILE' >/dev/null
FROM ubuntu:24.04
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
        build-essential pkg-config gettext curl ca-certificates \
        libgtk-4-dev libadwaita-1-dev libssl-dev libdbus-1-dev \
    && rm -rf /var/lib/apt/lists/*
RUN curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable
ENV PATH=/root/.cargo/bin:$PATH
DOCKERFILE

# Created here, so it belongs to the user and not to root in the container.
mkdir -p target/ubuntu24.04
# Separate target directory: the host build links against newer libraries.
docker run --rm \
    -v "$PWD":/src -w /src \
    -v talkfast-cargo-registry:/root/.cargo/registry \
    -e CARGO_TARGET_DIR=/src/target/ubuntu24.04 \
    --user 0 \
    "$image" sh -c 'cargo build --release --locked -p talkfast; status=$?; chown -R '"$(id -u):$(id -g)"' /src/target/ubuntu24.04; exit $status'

stage=target/dist/$name
rm -rf "$stage"
mkdir -p "$stage/bin" "$stage/share"
install -m755 target/ubuntu24.04/release/talkfast "$stage/bin/talkfast"
for po in crates/talkfast/po/*.po; do
    lang=$(basename "$po" .po)
    mkdir -p "$stage/share/locale/$lang/LC_MESSAGES"
    msgfmt --check -o "$stage/share/locale/$lang/LC_MESSAGES/talkfast.mo" "$po"
done
cp data/com.nbarby.TalkFast.desktop.in data/com.nbarby.TalkFast.service.in "$stage/share/"
cp packaging/install.sh packaging/uninstall.sh packaging/README.txt LICENSE "$stage/"
tar -C target/dist -czf "target/dist/$name.tar.gz" "$name"
sha256sum "target/dist/$name.tar.gz" | sed 's|target/dist/||' > "target/dist/$name.tar.gz.sha256"
echo "target/dist/$name.tar.gz"
