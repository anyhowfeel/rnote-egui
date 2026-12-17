FROM rust:1.100-bookworm AS build
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src ./src
ENV RUSTFLAGS="-Ctarget-feature=+crt-static"
RUN target="$(rustc -vV | sed -n 's/^host: //p')" && \
    cargo build --locked --release --target "$target" && \
    install -m 0555 "target/$target/release/rnote-workspace" /workspace && \
    mkdir -p -m 0700 /rootfs/data

FROM scratch
COPY --from=build --chown=65532:65532 /rootfs/ /
COPY --from=build /workspace /workspace
ENV RNOTE_BIND=0.0.0.0 RNOTE_DB=/data/workspace.sqlite
USER 65532:65532
EXPOSE 8787
HEALTHCHECK --interval=30s --timeout=5s --retries=3 CMD ["/workspace", "--healthcheck"]
ENTRYPOINT ["/workspace"]
