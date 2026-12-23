FROM rust:1-alpine AS build

WORKDIR /src
COPY Cargo.toml Cargo.lock build.rs ./
COPY .cargo ./.cargo
COPY src ./src
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    cargo build --locked --release --bin any-a2a && \
    cp target/release/any-a2a /any-a2a

FROM gcr.io/distroless/static-debian12:nonroot
COPY --from=build /any-a2a /usr/local/bin/any-a2a
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/any-a2a"]
CMD ["serve", "--config", "/etc/any-a2a/config.toml"]
