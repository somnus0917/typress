# Stage 1: Build binary
FROM rust:1.100-slim-bookworm AS builder

RUN apt-get update && apt-get install -y --no-install-recommends \
    gcc \
    libc6-dev \
    pkg-config \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app

# Cache compiled Cargo dependencies in a dedicated layer
COPY Cargo.toml Cargo.lock* ./
RUN mkdir -p src \
    && touch src/lib.rs \
    && printf 'fn main() {}\n' > src/main.rs \
    && (cargo build --release --locked || cargo build --release) \
    && cargo clean --release -p typress \
    && rm -rf src \
        target/release/deps/typress* \
        target/release/deps/libtypress* \
        target/release/typress* \
        target/release/libtypress* \
        target/release/.fingerprint/typress-* \
        target/release/build/typress*

# Build the real crate (reuses cached dependency layer above)
COPY migrations ./migrations
COPY templates ./templates
COPY static ./static
COPY src ./src

RUN touch src/lib.rs src/main.rs \
    && (cargo build --release --locked || cargo build --release)

# Stage 2: Minimal runtime image with CJK & emoji fonts for Typst PDF / SVG frames
FROM debian:bookworm-slim

# Keep sqlite3 for scripts/backup-db.sh WAL-safe online `.backup` snapshots.
# curl is omitted because the binary provides a lightweight `--healthcheck` flag.
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    fontconfig \
    fonts-noto-cjk \
    fonts-noto-color-emoji \
    sqlite3 \
    && fc-cache -fv \
    && rm -rf /var/lib/apt/lists/*

RUN groupadd --system --gid 999 typress \
    && useradd --system --uid 999 --gid 999 --create-home --home-dir /data --shell /usr/sbin/nologin typress \
    && mkdir -p /data/pdf-cache /data/img-cache /data/typst-packages \
    && chown -R typress:typress /data

LABEL org.opencontainers.image.source="https://github.com/somnus0917/typress"

COPY --from=builder --chown=root:root --chmod=0755 /app/target/release/typress /usr/local/bin/typress

USER typress
WORKDIR /data

ENV BIND_ADDR=0.0.0.0:3000 \
    DATA_DIR=/data

VOLUME ["/data"]
EXPOSE 3000

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD ["/usr/local/bin/typress", "--healthcheck"]

ENTRYPOINT ["/usr/local/bin/typress"]
