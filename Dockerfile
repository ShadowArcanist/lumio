# Build stage
FROM rust:1.93.0-alpine AS builder

WORKDIR /app

# Install required dependencies for building
RUN apk add --no-cache musl-dev openssl-dev pkgconfig

# Copy Cargo files first for better caching
COPY Cargo.toml Cargo.lock ./

# Copy source code
COPY src ./src

# Build the application
RUN cargo build --release

# Runtime stage
FROM alpine:latest

WORKDIR /app

# Install CA certificates for HTTPS requests and procps for health check
RUN apk add --no-cache ca-certificates procps

# Create non-root user for security
RUN adduser -D -s /bin/sh monitor

# Copy the binary from builder
COPY --from=builder /app/target/release/monitor /usr/local/bin/monitor

# Create data directory with proper permissions for the monitor user
RUN mkdir -p /data && chown monitor:monitor /data && chmod 755 /data

# Set ownership
RUN chown -R monitor:monitor /app

# Switch to non-root user
USER monitor

# Health check - extremely lightweight process check
HEALTHCHECK --interval=30s --timeout=3s --start-period=10s --retries=3 \
  CMD pgrep -x monitor > /dev/null || exit 1

# Run the daemon by default
ENTRYPOINT ["monitor"]
CMD ["daemon"]