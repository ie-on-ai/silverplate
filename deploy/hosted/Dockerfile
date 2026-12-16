# The hosted checker: the server and the free packs, nothing else.
# Build the config folder first: python3 -I scripts/hosted-config.py --packs-repo DIR --out deploy/hosted/config
# Then, from the repository root: docker build -f deploy/hosted/Dockerfile -t silverplate-hosted .
FROM rust:1 AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked --no-default-features --features hosted

FROM debian:stable-slim
COPY --from=build /src/target/release/silverplate /srv/silverplate/silverplate
COPY deploy/hosted/config /srv/silverplate/config
USER 65534
EXPOSE 8080
CMD ["/srv/silverplate/silverplate", "serve", "--config", "/srv/silverplate/config", "--bind", "0.0.0.0", "--port", "8080"]
