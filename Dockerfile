FROM rust:bookworm AS build
WORKDIR /workspace

COPY Cargo.toml Cargo.lock ./
COPY database ./database
COPY libraries ./libraries

RUN cargo build --release -p db-node

FROM debian:bookworm-slim
WORKDIR /app

COPY --from=build /workspace/target/release/db-node /usr/local/bin/db-node

ENV DB_BIND_ADDR=127.0.0.1:4400
ENV DB_SERVER_NAME=db-node
ENV DB_USERNAME=admin
ENV DB_PASSWORD=admin
ENV DB_DATA_DIR=/var/lib/db-node
ENV DB_TLS_MODE=disabled

VOLUME ["/var/lib/db-node"]

CMD ["db-node", "serve"]
