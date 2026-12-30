#!/usr/bin/env bash
# WAL-safe online SQLite backup script for Typress (run on the Docker host / cron).
#
# Environment variables:
#   CONTAINER_NAME  Docker container name (default: typress)
#   BACKUP_DIR      Host directory for compressed backups (default: ./backups)
#   RETENTION_DAYS  Number of days to retain old backups (default: 14)

set -euo pipefail
umask 077

CONTAINER_NAME="${CONTAINER_NAME:-typress}"
BACKUP_DIR="${BACKUP_DIR:-./backups}"
RETENTION_DAYS="${RETENTION_DAYS:-14}"

if [[ "$BACKUP_DIR" != "/" ]]; then
    BACKUP_DIR="${BACKUP_DIR%/}"
fi

if ! [[ "$RETENTION_DAYS" =~ ^[0-9]+$ ]]; then
    echo "Error: RETENTION_DAYS must be a non-negative integer, got: ${RETENTION_DAYS}" >&2
    exit 1
fi

for cmd in docker gzip find; do
    if ! command -v "$cmd" >/dev/null 2>&1; then
        echo "Error: required command not found: ${cmd}" >&2
        exit 1
    fi
done

mkdir -p "$BACKUP_DIR"

TIMESTAMP="$(date +%Y%m%d-%H%M%S)"
CONTAINER_TMP="/tmp/blog-backup.db"
HOST_RAW_TMP="${BACKUP_DIR}/.blog-${TIMESTAMP}-$$.db.tmp"
HOST_GZ_TMP="${BACKUP_DIR}/.blog-${TIMESTAMP}-$$.db.gz.tmp"
FINAL_BACKUP="${BACKUP_DIR}/blog-${TIMESTAMP}.db.gz"
CONTAINER_TMP_ACTIVE=0

cleanup() {
    rm -f "$HOST_RAW_TMP" "$HOST_GZ_TMP"
    if [[ "$CONTAINER_TMP_ACTIVE" -eq 1 ]]; then
        docker exec "$CONTAINER_NAME" rm -f "$CONTAINER_TMP" >/dev/null 2>&1 || true
    fi
}
trap cleanup EXIT

# 1. Create a WAL-safe, consistent snapshot inside the running container.
CONTAINER_TMP_ACTIVE=1
docker exec "$CONTAINER_NAME" rm -f "$CONTAINER_TMP"
docker exec "$CONTAINER_NAME" sqlite3 /data/blog.db ".timeout 5000" ".backup '/tmp/blog-backup.db'"

# 2. Copy the snapshot to the host and remove the container temporary file.
docker cp "${CONTAINER_NAME}:${CONTAINER_TMP}" "$HOST_RAW_TMP"
docker exec "$CONTAINER_NAME" rm -f "$CONTAINER_TMP"
CONTAINER_TMP_ACTIVE=0

if [[ ! -s "$HOST_RAW_TMP" ]]; then
    echo "Error: copied database backup is empty: ${HOST_RAW_TMP}" >&2
    exit 1
fi

# 3. Compress with maximum compression and verify integrity before committing.
gzip -9 -c "$HOST_RAW_TMP" > "$HOST_GZ_TMP"
rm -f "$HOST_RAW_TMP"

if [[ ! -s "$HOST_GZ_TMP" ]]; then
    echo "Error: compressed backup file is empty: ${HOST_GZ_TMP}" >&2
    exit 1
fi
gzip -t "$HOST_GZ_TMP"

mv -f "$HOST_GZ_TMP" "$FINAL_BACKUP"

# 4. Prune backups older than RETENTION_DAYS days (only after the new backup succeeds).
find "$BACKUP_DIR" -maxdepth 1 -type f -name 'blog-*.db.gz' -mtime "+${RETENTION_DAYS}" -delete

BACKUP_SIZE="$(du -h "$FINAL_BACKUP" | cut -f1)"
echo "[$(date '+%Y-%m-%dT%H:%M:%S%z')] Backup completed: ${FINAL_BACKUP} (${BACKUP_SIZE})"
