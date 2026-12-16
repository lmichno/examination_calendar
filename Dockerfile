FROM mirror.gcr.io/library/rust:1.100.1-alpine3.25@sha256:2f8c15e04967a212aa08ed42123f793030e0db65b3d5da840b54cc48ef4bd51b AS build
# aws-lc-sys (rustls) and rusqlite (bundled) compile C: build-base gives gcc, make and musl-dev.
RUN apk add --no-cache build-base
# The image rustc is the pin. rust-toolchain.toml stays excluded: the official image is a minimal rustup profile
# without clippy/rustfmt, so rustup would try to download them during the build.
ENV RUSTUP_TOOLCHAIN=1.100.1
WORKDIR /src
COPY . .
RUN cargo build --release --locked \
    && mkdir /empty-data

FROM gcr.io/distroless/static:nonroot@sha256:8ce6dd87e9823c5b48dcfb2c8604714ccb351ce59607327bcc4957448da279b5
LABEL org.opencontainers.image.source="https://github.com/lmichno/examination_calendar"
COPY --from=build /src/target/release/terminy /usr/local/bin/terminy
COPY --from=build --chown=65532:65532 /empty-data /data
ENV DATABASE_PATH=/data/terminy.db
USER 65532:65532
EXPOSE 8080
ENTRYPOINT ["terminy"]
CMD ["serve"]
