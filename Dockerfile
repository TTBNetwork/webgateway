# syntax=docker/dockerfile:1.7

# Reproducible multi-stage image:
#   frontend -> panel static files
#   builder  -> dashboard / gateway / webgateway-mnt
#   runtime  -> Debian slim, non-root UID/GID 10001
#
# Build locally:
#   docker build -t webgateway:local .
# Build with release metadata:
#   docker build -t webgateway:0.1.0 --build-arg WEBGATEWAY_VERSION=0.1.0 \
#     --build-arg VCS_REF="$(git rev-parse HEAD)" .

ARG NODE_VERSION=24
ARG RUST_VERSION=1.100
ARG PNPM_VERSION=12.14.0
ARG DEBIAN_RELEASE=bookworm

FROM node:${NODE_VERSION}-${DEBIAN_RELEASE}-slim AS frontend
ARG PNPM_VERSION
WORKDIR /src

# The lockfile is the source of truth; pnpm must match the version that
# generated dashboard/frontend/pnpm-lock.yaml.
RUN npm install --global "pnpm@${PNPM_VERSION}" \
 && pnpm --version

COPY dashboard/frontend/package.json \
     dashboard/frontend/pnpm-lock.yaml \
     dashboard/frontend/pnpm-workspace.yaml \
     ./
RUN --mount=type=cache,id=pnpm-store,target=/pnpm-store \
    pnpm install --frozen-lockfile --store-dir=/pnpm-store

COPY dashboard/frontend/ ./
RUN pnpm run build

FROM rust:${RUST_VERSION}-${DEBIAN_RELEASE} AS builder
WORKDIR /src

ENV CARGO_PROFILE_RELEASE_STRIP=symbols \
    CARGO_NET_RETRY=5 \
    CARGO_TERM_COLOR=always

COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY dashboard/backend ./dashboard/backend
COPY gateway ./gateway
COPY mnt ./mnt
COPY vendor ./vendor

RUN --mount=type=cache,id=cargo-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=cargo-git,target=/usr/local/cargo/git \
    --mount=type=cache,id=cargo-target,target=/src/target \
    cargo build --release --locked -p dashboard -p gateway -p webgateway-mnt \
 && mkdir -p /out \
 && cp target/release/dashboard target/release/gateway target/release/webgateway-mnt /out/

FROM debian:${DEBIAN_RELEASE}-slim AS runtime

ARG WEBGATEWAY_VERSION=dev
ARG VCS_REF=unknown

LABEL org.opencontainers.image.title="WebGateway" \
      org.opencontainers.image.description="WebGateway control plane and edge node" \
      org.opencontainers.image.source="https://github.com/TTBNetwork/webgateway" \
      org.opencontainers.image.documentation="https://github.com/TTBNetwork/webgateway/blob/master/deployment.md" \
      org.opencontainers.image.revision="${VCS_REF}" \
      org.opencontainers.image.version="${WEBGATEWAY_VERSION}"

# curl is used by the Compose healthchecks; ca-certificates is required for
# ACME and HTTPS upstreams. Keep the runtime free of build toolchains.
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl libgcc-s1 \
 && rm -rf /var/lib/apt/lists/* \
 && groupadd --system --gid 10001 webgateway \
 && useradd --system --uid 10001 --gid webgateway --home-dir /app --shell /usr/sbin/nologin webgateway

WORKDIR /app

COPY --from=builder /out/dashboard /app/bin/dashboard
COPY --from=builder /out/gateway /app/bin/gateway
COPY --from=builder /out/webgateway-mnt /app/bin/webgateway-mnt
COPY --from=frontend /src/dist /app/panel
COPY docker/entrypoint.sh /usr/local/bin/webgateway-entrypoint

RUN chmod 0755 /app/bin/dashboard /app/bin/gateway /app/bin/webgateway-mnt \
              /usr/local/bin/webgateway-entrypoint \
 && mkdir -p /run/webgateway \
 && chown 10001:10001 /run/webgateway

ENV PATH="/app/bin:${PATH}" \
    DASHBOARD_STATIC_DIR=/app/panel \
    MNT_SOCKET=/run/webgateway/mnt.sock

USER 10001:10001
EXPOSE 3000 80 443
STOPSIGNAL SIGTERM

ENTRYPOINT ["/usr/local/bin/webgateway-entrypoint"]
CMD ["dashboard"]
