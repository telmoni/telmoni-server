# syntax=docker/dockerfile:1.7
# The server image. Build from the repository root:
#   docker build -t telmoni .
#
# One binary, both jobs: the default command serves, and `migrate` as the
# container's arguments applies the schema and exits.
#
# Required at run time, to serve: PUBLIC_URL, APP_DATABASE_URL and the
# OIDC_* settings. To migrate: DATABASE_URL alone. `.env.example` lists
# every setting.

# The compiler rust-toolchain.toml pins. The two move together.
FROM rust:1.100.0-slim-bookworm@sha256:bb875b0f8ce726053e259034848c471840e96bfe591fd52556178ae9a05e6126 AS builder

# The bundler, at the version of `topcoat` in Cargo.toml.
ARG TOPCOAT_VERSION=0.12.1
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    cargo install topcoat-cli --version "${TOPCOAT_VERSION}" --locked

WORKDIR /src
COPY rust-toolchain.toml Cargo.toml Cargo.lock Topcoat.toml ./
COPY crates/ crates/
COPY xtask/ xtask/

# Builds the binary and, beside it, the assets it serves. The caches hold the
# registry and the build tree between builds, so the two results are copied
# out of them.
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/src/target,sharing=locked \
    topcoat asset bundle --release --package telmoni-server --bin telmoni-server \
 && mkdir /out \
 && cp target/release/telmoni-server /out/telmoni-server \
 && cp -r target/release/assets /out/assets

# No shell and no package manager, and it runs as a user without privileges.
FROM gcr.io/distroless/cc-debian13:nonroot@sha256:46bae1955087b0be4992274c775bbc94896c664fad4a45c0ab0cbbb6d4cf47ea

LABEL org.opencontainers.image.title="telmoni" \
      org.opencontainers.image.licenses="Apache-2.0"

WORKDIR /app
COPY --from=builder /out/telmoni-server /app/telmoni-server
COPY --from=builder /out/assets /app/assets

# A container's address is its own, so the server listens on every interface.
# DISABLE_WEBSITE=false serves the home page and guides too.
ENV HOST=0.0.0.0 \
    PORT=3000 \
    TELMONI_LOG_FORMAT=json \
    DISABLE_WEBSITE=true
EXPOSE 3000

USER nonroot:nonroot
ENTRYPOINT ["/app/telmoni-server"]
