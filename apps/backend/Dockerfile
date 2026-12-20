# syntax=docker/dockerfile:1.7
FROM rust:1.95-alpine3.23 AS builder
WORKDIR /app
RUN apk add --no-cache musl-dev
ENV CARGO_TARGET_DIR=/target

COPY Cargo.toml Cargo.lock ./
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/target \
    mkdir src && echo 'fn main() {}' >src/main.rs && cargo build --locked --release

COPY src ./src
COPY migrations ./migrations
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/target \
    touch src/main.rs && cargo build --locked --release && cp /target/release/council-backend /app/

FROM alpine:3.23
WORKDIR /app
# Custom Compose UIDs need traversal to reach the private bind mounts inside data.
RUN apk add --no-cache ca-certificates && mkdir logs data && chown 1000:1000 logs data && chmod 750 logs && chmod 751 data
COPY --from=builder /app/council-backend /usr/local/bin/
USER 1000:1000
EXPOSE 8080
CMD ["/usr/local/bin/council-backend"]
