# The Switchboard server with the web app. Build with the repository as context:
#   docker build -t switchboard .
#
# The versions match toolchain.env.
FROM node:26.15.1-trixie-slim AS web
WORKDIR /src/ts
RUN npm install --global pnpm@10.33.0
COPY ts/pnpm-lock.yaml ./
RUN pnpm fetch
COPY ts ./
RUN pnpm install --frozen-lockfile --offline && pnpm --filter @this/switchboard-app build

FROM rust:1.101.0-trixie AS server
WORKDIR /src
COPY db db
COPY prompt prompt
COPY rs rs
RUN cd rs && cargo build --release --locked -p switchboard-server

FROM gcr.io/distroless/cc-debian13:nonroot
COPY --from=server /src/rs/target/release/switchboard /usr/local/bin/switchboard
COPY --from=web /src/ts/app/dist /srv/web
ARG SWITCHBOARD_VERSION=dev
ENV SWITCHBOARD_VERSION=$SWITCHBOARD_VERSION LISTEN=0.0.0.0:8080 WEB_DIR=/srv/web
USER 65532:65532
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/switchboard"]
