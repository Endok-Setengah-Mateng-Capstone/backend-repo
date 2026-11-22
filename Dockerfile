# Build stage: release binary (migrations are embedded by sqlx::migrate!).
FROM rust:1.97-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src src
COPY migrations migrations
RUN cargo build --release --locked --bin backend

# Runtime stage: slim image, non-root user.
FROM debian:bookworm-slim
RUN useradd --system --uid 10001 --no-create-home app
COPY --from=build /src/target/release/backend /usr/local/bin/backend
USER app
ENV BIND_ADDR=0.0.0.0:3000
EXPOSE 3000
CMD ["backend"]
