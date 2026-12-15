# syntax=docker/dockerfile:1

# Debian 13 everywhere, so the binary and the runtime share the same glibc.
FROM rust:1-trixie AS builder
WORKDIR /src
COPY Cargo.toml Cargo.lock config.example.toml ./
COPY src ./src
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    CARGO_PROFILE_RELEASE_STRIP=true cargo build --release --locked \
    && cp target/release/gerty /gerty \
    && mkdir -p /rootfs/etc/gerty /rootfs/var/lib/gerty

# The current CA bundle from Debian's security and stable updates, not the one baked into
# the base image. Refresh it with: docker build --pull --no-cache-filter certs .
FROM debian:trixie-slim AS certs
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && update-ca-certificates \
    && rm -rf /var/lib/apt/lists/*

FROM gcr.io/distroless/cc-debian13
COPY --from=certs /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
# Only this bundle is trusted; certificate directories of the base image are not read.
ENV SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt
COPY --from=builder /rootfs/ /
COPY --from=builder /gerty /usr/local/bin/gerty
VOLUME ["/etc/gerty", "/var/lib/gerty"]
ENTRYPOINT ["/usr/local/bin/gerty"]
CMD ["-c", "/etc/gerty/config.toml"]
