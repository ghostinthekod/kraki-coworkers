# One image recipe for every service in the workspace:
#   docker build --build-arg PACKAGE=coworker-gateway --build-arg BIN=coworker-gateway .
# BuildKit cache mounts keep the cargo registry and target dir between builds.
FROM rust:1-slim-trixie AS build
ARG PACKAGE
ARG BIN
WORKDIR /src
# For the injection classifier (ADR 0008): ort downloads ONNX Runtime at build time over native
# TLS (OpenSSL headers, build only) and links it statically (needs the C++ standard library; the
# runtime image already has libstdc++6).
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config libssl-dev g++ \
    && rm -rf /var/lib/apt/lists/*
COPY Cargo.toml Cargo.lock ./
COPY crates crates
COPY xtask xtask
# sharing=locked: Compose builds the images in parallel; one cache, one build at a time.
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/src/target,sharing=locked \
    cargo build --release -p "$PACKAGE" && cp "target/release/$BIN" /service

FROM debian:trixie-slim
RUN useradd --uid 10001 --no-create-home app
COPY --from=build /service /usr/local/bin/service
USER 10001
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/service"]
