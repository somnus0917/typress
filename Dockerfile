# Stage 1: Build binary
FROM rust:1-slim-bookworm AS builder

RUN apt-get update && apt-get install -y --no-install-recommends \
    gcc \
    libc6-dev \
    pkg-config \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app

COPY Cargo.toml Cargo.lock* ./
COPY migrations ./migrations
COPY templates ./templates
COPY static ./static
COPY src ./src

RUN cargo build --release --locked || cargo build --release

# Stage 2: Minimal runtime image with CJK & emoji fonts for Typst PDF / SVG frames
FROM debian:bookworm-slim

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    curl \
    fontconfig \
    fonts-noto-cjk \
    fonts-noto-color-emoji \
    && fc-cache -fv \
    && rm -rf /var/lib/apt/lists/*

RUN useradd --system --create-home --home-dir /data --shell /usr/sbin/nologin typress \
    && mkdir -p /data/pdf-cache /data/img-cache /data/typst-packages \
    && chown -R typress:typress /data

COPY --from=builder /app/target/release/typress /usr/local/bin/typress

USER typress
WORKDIR /data

ENV BIND_ADDR=0.0.0.0:3000 \
    DATA_DIR=/data

VOLUME ["/data"]
EXPOSE 3000

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD curl -fsS http://127.0.0.1:3000/healthz || exit 1

ENTRYPOINT ["/usr/local/bin/typress"]
