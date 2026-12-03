# syntax=docker/dockerfile:1
# Compila todos os binários Rust do projeto numa imagem só.
# Cada serviço do docker-compose usa esta imagem com um comando diferente.

FROM rust:1.100-slim-trixie AS build
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY openfga ./openfga
# Os "cache mounts" guardam as dependências já baixadas e compiladas entre builds:
# só o primeiro build é lento; depois, só o que mudou é recompilado.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/app/target \
    cargo build --release --locked \
 && mkdir -p /out \
 && find target/release -maxdepth 1 -type f -perm -u+x -exec cp {} /out/ \;

FROM debian:trixie-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/*
COPY --from=build /out/ /usr/local/bin/
