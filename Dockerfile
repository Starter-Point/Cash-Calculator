FROM rust:1.92-bookworm AS build
WORKDIR /src
COPY server/ ./
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked && cp target/release/calculator-server /usr/local/bin/

FROM debian:bookworm-slim
RUN useradd --system --uid 10001 app
WORKDIR /app
COPY --from=build /usr/local/bin/calculator-server /usr/local/bin/
COPY public/ /app/public/
USER app
ENV BIND=0.0.0.0:8080 PUBLIC_DIR=/app/public GOOGLE_SA_KEY=/app/secrets/google-sa.json
EXPOSE 8080
CMD ["calculator-server"]
