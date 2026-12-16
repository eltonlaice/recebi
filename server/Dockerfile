FROM rust:1.90-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked

FROM debian:bookworm-slim
COPY --from=build /src/target/release/recebi /usr/local/bin/recebi
USER nobody
EXPOSE 8080
CMD ["recebi"]
