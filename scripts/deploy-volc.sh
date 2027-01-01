#!/usr/bin/env bash
# Fast pull-based deployment script for volc-cloud (run on the Docker host).
# Pulls prebuilt images published by GitHub Actions to GHCR via the NJU mirror,
# falling back to ghcr.io if the mirror is unavailable or lagging.

set -euo pipefail

TAG="${1:-latest}"
IMAGE_REPO="${IMAGE_REPO:-somnus0917/typress}"
PRIMARY_REGISTRY="${PRIMARY_REGISTRY:-ghcr.nju.edu.cn}"
FALLBACK_REGISTRY="${FALLBACK_REGISTRY:-ghcr.io}"
APP_DIR="${APP_DIR:-/root/typress}"
LOCAL_IMAGE="${LOCAL_IMAGE:-typress-typress:latest}"
ROLLBACK_IMAGE="${ROLLBACK_IMAGE:-typress-typress:rollback}"
CONTAINER_NAME="${CONTAINER_NAME:-typress}"
HEALTH_TIMEOUT_SECS="${HEALTH_TIMEOUT_SECS:-45}"

cd "$APP_DIR"

echo "=== 1. Pre-deploy WAL backup ==="
./backup-db.sh

echo "=== 2. Pull image (${IMAGE_REPO}:${TAG}) ==="
PULLED_IMAGE=""
USED_REGISTRY=""
PULL_START="$(date +%s)"

PRIMARY_REF="${PRIMARY_REGISTRY}/${IMAGE_REPO}:${TAG}"
FALLBACK_REF="${FALLBACK_REGISTRY}/${IMAGE_REPO}:${TAG}"

if docker pull "$PRIMARY_REF"; then
    PULLED_IMAGE="$PRIMARY_REF"
    USED_REGISTRY="$PRIMARY_REGISTRY"
else
    echo "Primary mirror ${PRIMARY_REGISTRY} failed; falling back to ${FALLBACK_REGISTRY}..." >&2
    docker pull "$FALLBACK_REF"
    PULLED_IMAGE="$FALLBACK_REF"
    USED_REGISTRY="$FALLBACK_REGISTRY"
fi

PULL_END="$(date +%s)"
PULL_ELAPSED="$((PULL_END - PULL_START))"
echo "Pulled ${PULLED_IMAGE} via ${USED_REGISTRY} in ${PULL_ELAPSED}s"

echo "=== 3. Pre-cutover checks ==="
ID_OUT="$(docker run --rm --entrypoint id "$PULLED_IMAGE")"
echo "image_id_check: ${ID_OUT}"
if [[ "$ID_OUT" != *"uid=999(typress)"* ]]; then
    echo "Error: expected uid=999(typress), got: ${ID_OUT}" >&2
    exit 1
fi

docker run --rm -i --entrypoint /usr/local/bin/typress "$PULLED_IMAGE" --compile-worker </dev/null
echo "worker_eof_check: ok"

SQLITE_VER="$(docker run --rm --entrypoint sqlite3 "$PULLED_IMAGE" --version)"
echo "sqlite3_check: ${SQLITE_VER}"

echo "=== 4. Tag rollback and promote new image ==="
OLD_ID="none"
if docker image inspect "$LOCAL_IMAGE" >/dev/null 2>&1; then
    OLD_ID="$(docker image inspect "$LOCAL_IMAGE" --format '{{.Id}}')"
    docker tag "$LOCAL_IMAGE" "$ROLLBACK_IMAGE"
    echo "Rollback tagged: ${ROLLBACK_IMAGE} -> ${OLD_ID}"
fi

docker tag "$PULLED_IMAGE" "$LOCAL_IMAGE"
NEW_ID="$(docker image inspect "$LOCAL_IMAGE" --format '{{.Id}}')"
echo "Promoted: ${LOCAL_IMAGE} -> ${NEW_ID}"

echo "=== 5. Recreate container and wait for healthcheck ==="
docker compose up -d --force-recreate "$CONTAINER_NAME"

MAX_POLLS="$(((HEALTH_TIMEOUT_SECS + 2) / 3))"
if [[ "$MAX_POLLS" -lt 1 ]]; then
    MAX_POLLS=1
fi

HEALTHY=0
for i in $(seq 1 "$MAX_POLLS"); do
    ST="$(docker inspect "$CONTAINER_NAME" --format '{{.State.Status}} {{.State.Health.Status}}' 2>/dev/null || echo 'missing missing')"
    echo "poll ${i}/${MAX_POLLS}: ${ST}"
    if [[ "$ST" == "running healthy" ]]; then
        HEALTHY=1
        break
    fi
    if [[ "$ST" =~ ^(exited|dead|restarting) ]]; then
        break
    fi
    sleep 3
done

if [[ "$HEALTHY" -ne 1 ]]; then
    echo "Error: container failed healthcheck; recent logs:" >&2
    docker logs --tail 50 "$CONTAINER_NAME" >&2 || true
    if [[ "$OLD_ID" != "none" ]]; then
        echo "Rolling back to ${ROLLBACK_IMAGE} (${OLD_ID})..." >&2
        docker tag "$ROLLBACK_IMAGE" "$LOCAL_IMAGE"
        docker compose up -d --force-recreate "$CONTAINER_NAME"
    fi
    exit 1
fi

docker exec "$CONTAINER_NAME" /usr/local/bin/typress --healthcheck
curl -fsS http://127.0.0.1:3000/healthz
echo ""

docker image prune -f >/dev/null 2>&1 || true

echo "=== Deploy complete ==="
echo "registry=${USED_REGISTRY} tag=${TAG} pull_secs=${PULL_ELAPSED} old_id=${OLD_ID} new_id=${NEW_ID}"
