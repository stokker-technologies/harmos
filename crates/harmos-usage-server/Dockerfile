# Harmos — SPDX-License-Identifier: Apache-2.0
# Usage Server; Build It From the Repository Root: docker build --file crates/harmos-usage-server/Dockerfile .
FROM rust:1.101.0-slim-trixie@sha256:80ef3a39857119e38e07dec5b547e64e0834a0454a94786fd3b4addf82d18f97 AS build
WORKDIR /source
COPY . .
RUN cargo build --release --locked --package harmos-usage-server && mkdir /data

FROM gcr.io/distroless/cc-debian13:nonroot@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd
ARG REVISION
LABEL org.opencontainers.image.source="https://github.com/stokker-technologies/harmos" \
      org.opencontainers.image.description="Server for opt-in usage reports" \
      org.opencontainers.image.licenses="Apache-2.0" \
      org.opencontainers.image.revision="${REVISION}"
COPY --from=build /source/target/release/harmos-usage-server /usr/local/bin/
COPY LICENSE NOTICE /licenses/
# A New Named Volume Takes Over the Owner of This Folder.
COPY --from=build --chown=65532:65532 /data /data
USER 65532:65532
VOLUME /data
EXPOSE 8080 8081
HEALTHCHECK --interval=30s --timeout=12s CMD ["harmos-usage-server", "health"]
ENTRYPOINT ["harmos-usage-server"]
