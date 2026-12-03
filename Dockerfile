# syntax=docker/dockerfile:1.7

# Runtime-only image. The release artifacts are built OUTSIDE Docker by
# scripts/package-release.sh and compressed into release/webgateway-linux-amd64.tar.gz
# (the same build-on-the-runner pattern as v1). This Dockerfile never runs
# cargo, pnpm or node.
#
# Build:
#   ./scripts/package-release.sh
#   docker build -t webgateway:local .
# Debian 13 (trixie, glibc 2.41): matches v1 and can run release binaries
# produced on Ubuntu 24.04/26.04 build hosts. Debian 12 bookworm (glibc 2.36)
# is too old for those binaries.
FROM debian:13-slim AS runtime

ARG WEBGATEWAY_VERSION=dev
ARG VCS_REF=unknown

LABEL org.opencontainers.image.title="WebGateway" \
      org.opencontainers.image.description="WebGateway control plane and edge node" \
      org.opencontainers.image.source="https://github.com/TTBNetwork/webgateway" \
      org.opencontainers.image.documentation="https://github.com/TTBNetwork/webgateway/blob/master/docs/deployment.md" \
      org.opencontainers.image.revision="${VCS_REF}" \
      org.opencontainers.image.version="${WEBGATEWAY_VERSION}"

# curl and bash are used by the Compose healthchecks; ca-certificates is
# required for ACME and HTTPS upstreams. Keep the runtime free of build
# toolchains.
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl libgcc-s1 bash \
 && rm -rf /var/lib/apt/lists/* \
 && groupadd --system --gid 10001 webgateway \
 && useradd --system --uid 10001 --gid webgateway --home-dir /app --shell /usr/sbin/nologin webgateway

WORKDIR /app

# The archive contains VERSION, entrypoint.sh,
# bin/{dashboard,gateway,webgateway-mnt,gateway-supervisor} and panel/; ADD
# extracts it into /app. DL3020 is suppressed because extraction
# is exactly what we want here (the archive is built outside Docker).
# hadolint ignore=DL3020
ADD release/webgateway-linux-amd64.tar.gz /app/

RUN chmod 0755 /app/bin/dashboard /app/bin/gateway /app/bin/webgateway-mnt /app/bin/gateway-supervisor /app/entrypoint.sh \
 && mkdir -p /run/webgateway \
 && chown 10001:10001 /run/webgateway

ENV PATH="/app/bin:${PATH}" \
    DASHBOARD_STATIC_DIR=/app/panel \
    MNT_SOCKET=/run/webgateway/mnt.sock

USER 10001:10001
EXPOSE 3000 80 443
STOPSIGNAL SIGTERM

ENTRYPOINT ["/app/entrypoint.sh"]
CMD ["dashboard"]
