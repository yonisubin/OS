# Rux32 in a container: `docker run -it ghcr.io/yonisubin/rux32`
# (quit with Ctrl-A then X, or type `poweroff`). Mount a volume on /data to
# keep the disk between runs: `docker run -it -v rux32:/data ...`.

FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
# rust-toolchain.toml pins the compiler version and targets.
RUN rustup show && cargo xtask bundle && \
    mkdir /out && tar -xzf target/bundle/rux32-*.tar.gz -C /out && mv /out/rux32-* /out/rux32

FROM debian:bookworm-slim
COPY --from=build /out/rux32 /opt/rux32
ENV RUX32_DATA=/data
VOLUME /data
ENTRYPOINT ["/opt/rux32/rux32"]
