# Build
FROM rust:1.100-slim-trixie AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked && install -D target/release/wicketgate /out/wicketgate

# Run: no shell, no package manager, not root
FROM gcr.io/distroless/cc-debian13:nonroot
COPY --from=build /out/wicketgate /usr/local/bin/wicketgate
EXPOSE 8080 9180
ENTRYPOINT ["/usr/local/bin/wicketgate"]
# The dashboard has no password. Publish port 9180 on 127.0.0.1 only.
CMD ["run", "--listen", "0.0.0.0:8080", "--dashboard", "0.0.0.0:9180", "--to", "http://site:3000"]
