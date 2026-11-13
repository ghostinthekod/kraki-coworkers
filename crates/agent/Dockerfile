# Built from the repository root: docker build -f crates/agent/Dockerfile .
FROM rust:1-slim-trixie AS build
WORKDIR /src
# Cache dependencies separately from sources: build once with stub sources.
COPY Cargo.toml Cargo.lock ./
COPY crates/agent/Cargo.toml crates/agent/
COPY xtask/Cargo.toml xtask/
RUN mkdir -p crates/agent/src xtask/src \
    && echo 'fn main() {}' > crates/agent/src/main.rs \
    && echo 'fn main() {}' > xtask/src/main.rs \
    && cargo build --release -p coworker-agent \
    && rm -rf crates/agent/src
COPY crates/agent/src crates/agent/src
RUN touch crates/agent/src/main.rs && cargo build --release -p coworker-agent

FROM debian:trixie-slim
RUN useradd --uid 10001 --no-create-home agent
COPY --from=build /src/target/release/coworker-agent /usr/local/bin/coworker-agent
USER 10001
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/coworker-agent"]
