#!/usr/bin/env bash
# 宿主和两个临时存储只共享回环网络，不发布端口，不挂载现有数据
set -euo pipefail
host=$(realpath "${1:?expected path to v3.69.1 codex-proxy-rs}")
archive=$(realpath "${2:?expected path to plugin.tar.gz}")
cd "$(dirname "$0")"
pg=
redis=
cleanup() {
    if [[ -n $redis ]]; then docker rm -fv "$redis" >/dev/null; fi
    if [[ -n $pg ]]; then docker rm -fv "$pg" >/dev/null; fi
}
trap cleanup EXIT
pg=$(docker run -d --pull never --network none -v /tools -e POSTGRES_HOST_AUTH_METHOD=trust \
    --add-host chatgpt.com:127.0.0.1 --add-host api.openai.com:127.0.0.1 --add-host auth.openai.com:127.0.0.1 \
    --add-host cli-chat-proxy.grok.com:127.0.0.1 --add-host auth.x.ai:127.0.0.1 \
    postgres:18-bookworm -c shared_preload_libraries=pg_stat_statements -c log_min_error_statement=panic)
network="container:$pg"
redis=$(docker run -d --pull never --network "$network" redis:8-alpine \
    redis-server --requirepass local-redis-test-only)
# 使用同版的 psql，在一次性卷中给测试进程提供客户端及依赖
docker exec -i "$pg" sh -e <<'SH'
    client=/usr/lib/postgresql/18/bin/psql
    cp "$client" /tools/
    ldd "$client" | awk '$3 ~ /^\// && $1 !~ /^(libc|libm|libpthread|libdl|librt|libresolv)\./ {print $3}' | xargs cp -L -t /tools
    for i in $(seq 1 60); do pg_isready -qh 127.0.0.1 && exit 0; sleep 0.5; done
    exit 1
SH
docker run --rm --pull never --network "$network" --volumes-from "$pg:ro" \
    -v "$host:/cpr:ro" -v "$archive:/plugin.tar.gz:ro" -v "$PWD:/suite:ro" \
    -w /tmp python:3.10-slim python -u /suite/host.py
