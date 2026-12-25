# wicketgate-web — the "paste a URL → security report" HTTP service.
#
# Build context is the REPOSITORY ROOT, not this directory, because wicketgate-web
# is a workspace member that depends on the other crates. From the repo root:
#
#   docker build -f wicketgate-web/Dockerfile -t wicketgate-web .
#   docker run -p 8099:8099 wicketgate-web
#
# See wicketgate-web/DEPLOY.md for the full guide.

# Build
FROM rust:1.100-slim-trixie AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p wicketgate-web && install -D target/release/wicketgate-web /out/wicketgate-web

# Run: no shell, no package manager, not root
FROM gcr.io/distroless/cc-debian13:nonroot
COPY --from=build /out/wicketgate-web /usr/local/bin/wicketgate-web
EXPOSE 8099
ENV WICKETGATE_WEB_ADDR=0.0.0.0:8099
ENTRYPOINT ["/usr/local/bin/wicketgate-web"]
