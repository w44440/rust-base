# 构建阶段
FROM rust:1.96-bookworm AS builder
WORKDIR /app

COPY Cargo.toml Cargo.lock ./
COPY migrations ./migrations
COPY src ./src
COPY tests ./tests

RUN cargo build --release --locked

# 运行阶段
FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/*

COPY --from=builder /app/target/release/qc-backend /usr/local/bin/qc-backend

EXPOSE 3000
ENTRYPOINT ["qc-backend"]
