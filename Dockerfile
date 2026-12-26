# Lodatium has no published binaries, so the image builds the server from source.
FROM rust:1-trixie AS build

# Thin LTO needs much less memory than the fat LTO of the release profile.
ARG CARGO_PROFILE_RELEASE_LTO=thin
ARG CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
ENV CARGO_PROFILE_RELEASE_LTO=${CARGO_PROFILE_RELEASE_LTO} \
    CARGO_PROFILE_RELEASE_CODEGEN_UNITS=${CARGO_PROFILE_RELEASE_CODEGEN_UNITS}

WORKDIR /src
COPY . .
# The first build downloads the Minecraft server jar from Mojang.
RUN cargo build --release --locked -p lodatium

FROM debian:trixie-slim

RUN apt-get -o Acquire::Retries=3 update && \
    DEBIAN_FRONTEND=noninteractive apt-get -o Acquire::Retries=3 install -y --no-install-recommends ca-certificates netcat-openbsd && \
    rm -rf /var/lib/apt/lists/* && \
    groupadd -g 2613 lodatium && \
    useradd -u 2613 -g lodatium -m -d /lodatium lodatium

COPY --from=build /src/target/release/lodatium /usr/local/bin/lodatium

WORKDIR /lodatium
USER lodatium:lodatium

ENV RUST_BACKTRACE=1
EXPOSE 25565 19132 19132/udp

ENTRYPOINT [ "lodatium" ]

HEALTHCHECK --interval=30s --timeout=3s --retries=3 \
    CMD nc -z 127.0.0.1 25565 || exit 1
