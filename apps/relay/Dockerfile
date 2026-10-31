# BURO Relay. Build from the repository root:
#   docker build -f apps/relay/Dockerfile -t buro-relay .
# Run behind TLS (Caddy, Fly.io, a load balancer): phones use wss://.
FROM rust:1-slim AS build
WORKDIR /src
COPY . .
RUN cargo build --release -p buro-relay

FROM debian:stable-slim
COPY --from=build /src/target/release/buro-relay /usr/local/bin/buro-relay
ENV BURO_RELAY_ADDR=0.0.0.0:8787
EXPOSE 8787
USER 65534
CMD ["buro-relay"]
