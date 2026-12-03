#!/bin/sh
set -eu
command="${1:-dashboard}"
if [ "$#" -gt 0 ]; then
  shift
fi
case "$command" in
  dashboard)
    exec /app/bin/dashboard "$@"
    ;;
  gateway)
    # Run the supervisor as the main process so docker kill -s USR2 can
    # hot-swap the binary mounted at /app/update/gateway. With compose
    # init: true, docker-init stays at PID 1 and forwards the signal. The image
    # binary is the fallback until the host mount contains a gateway file.
    if [ -x /app/bin/gateway-supervisor ]; then
      export GATEWAY_UPDATE_BIN=/app/update/gateway
      exec /app/bin/gateway-supervisor /app/bin/gateway
    fi
    exec /app/bin/gateway "$@"
    ;;
  mnt)
    exec /app/bin/webgateway-mnt "$@"
    ;;
  *)
    exec "$command" "$@"
    ;;
esac
