# Changelog
All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.14.3](https://github.com/alexrudy/hyperdriver/compare/v0.14.2...v0.14.3) - 2027-01-01

### <!-- 0 -->⛰️ Features

- Record metrics for requests and client connections

## [0.14.2](https://github.com/alexrudy/hyperdriver/compare/v0.14.1...v0.14.2) - 2026-12-31

### <!-- 0 -->⛰️ Features

- Accept connections from a chateau BindListener

### <!-- 1 -->🐛 Bug Fixes

- Log routine h1 connection closes at debug

## [0.14.0](https://github.com/alexrudy/hyperdriver/compare/v0.13.0...v0.14.0) - 2026-12-24

### <!-- 0 -->⛰️ Features

- [**breaking**] Finish deprecation of incoming adapter services
- [**breaking**] Body is !Sync, consistent with other crates like this.

## [0.13.0](https://github.com/alexrudy/hyperdriver/compare/v0.12.9...v0.13.0) - 2026-12-12

### Breaking changes

- Requests to `https` and `wss` URIs no longer fall back to a plaintext transport. Without a TLS configuration (the `tls` feature is off, or the client was built with `without_tls()`), these requests now fail with an error, including requests made by following a redirect. A transport that encrypts connections itself is exempt.
- Transports passed to the client `Builder` must now implement the new `TransportTls` trait, which reports whether the transport provides TLS. Use the new `DeclareTls` wrapper for transports from other crates.

### Features

- Add `TransportTls` and `DeclareTls` in `client::conn::transport`.

### Bugfix

- Handle authority (host and port) parsing in one shared module, so the client DNS and TLS code and the server SNI code agree.
- Wait for the full HTTP/2 prefix when it arrives split across reads, instead of picking a protocol version too early.
- `ConnectionWithInfo` keeps its connection info after the first connection, so it can be reused.

### Dependencies

- Bump `http` from 1.5.0 to 1.6.0.

## [0.12.9](https://github.com/alexrudy/hyperdriver/compare/v0.12.8...v0.12.9) - 2026-12-06

### <!-- 0 -->⛰️ Features

- tls provider configuration

### <!-- 1 -->🐛 Bug Fixes

- flaky echo_h2 test

## [0.12.8](https://github.com/alexrudy/hyperdriver/compare/v0.12.7...v0.12.8)

### Features

- *(info)* Improved connection info from chateau.

## [0.12.7](https://github.com/alexrudy/hyperdriver/compare/v0.12.6...v0.12.7) - 2026-09-23

## [0.12.6](https://github.com/alexrudy/hyperdriver/compare/v0.12.5...v0.12.6) - 2026-09-20

## [0.12.5](https://github.com/alexrudy/hyperdriver/compare/v0.12.4...v0.12.5) - 2026-08-18

## [0.12.4](https://github.com/alexrudy/hyperdriver/compare/v0.12.3...v0.12.4) - 2026-06-05

## [0.12.3](https://github.com/alexrudy/hyperdriver/compare/v0.12.2...v0.12.3) - 2026-01-24

### Bugfix

- *(client)* Ensure that the braid stream can be pooled in Chateau's connection pools.

## [0.9.0](https://github.com/alexrudy/hyperdriver/compare/v0.8.5...v0.9.0) - 2025-03-18

### <!-- 0 -->⛰️ Features

- Transport trait is dyn-compatible
- Add generic body type to PoolableConnection
- Connector Service
- Expose the client connector publicly.
- *(client)* Flexible APIs to leverage the TCP transport

## [0.8.5](https://github.com/alexrudy/hyperdriver/compare/v0.8.4...v0.8.5) - 2024-12-12

### <!-- 0 -->⛰️ Features

- client Transport trait now accepts http::request::Parts
- Allow client services to support a custom body type

## [0.8.4](https://github.com/alexrudy/hyperdriver/compare/v0.8.3...v0.8.4) - 2024-12-10

### <!-- 0 -->⛰️ Features

- Client connection upgrade support

### <!-- 1 -->🐛 Bug Fixes

- upgrades test doesn’t require TLS

## [0.8.0](https://github.com/alexrudy/hyperdriver/compare/v0.7.0...v0.8.0) - 2024-10-21

### <!-- 0 -->⛰️ Features

- Make connection pool generic over the key type
- Client pool can delay drop for checkout
- Client now uses Body type instead of Incoming for response bodies

### <!-- 1 -->🐛 Bug Fixes

- single threaded example pool key
- make connection trait object safe
- AcceptorCore and Braid should be opaque
- Mark errors as non_exhaustive
- Ensure that feature combinations compile in —test mode

### <!-- 2 -->🚜 Refactor

- consolidate BoxError and BoxFuture into common type aliases

## [0.7.0](https://github.com/alexrudy/hyperdriver/compare/v0.6.0...v0.7.0) - 2024-10-01

### <!-- 0 -->⛰️ Features

- expose tcp and unix listeners in stream module
- Improved span tracing
- improved tracing for checkouts
- refactor connector
- Make the happy eyeballs algorithm default timeout 30s
- [**breaking**] remove `TransportStream` type.
- [**breaking**] remove PID file module, publish as separate crate
- feat!(discovery): remove discovery support
- *(body)* [**breaking**] Remove the TryCloneRequest trait from the body module.
- *(client)* [**breaking**] Remove support for retries from the client

### <!-- 1 -->🐛 Bug Fixes

- Ensure that services polled to readiness are used directly

### <!-- 7 -->⚙️ Miscellaneous Tasks

- update dependencies
- cargo-deny configuration tweaks
- Add cargo-deny to CI
- improve checkout docs
- Bump rustls-native-certs from 0.7.2 to 0.8.0
- fix docstrings so clippy in rust-1.82 is happy
- Bump webpki-roots from 0.26.3 to 0.26.5
- Bump tokio from 1.39.3 to 1.40.0
- Bump tower from 0.5.0 to 0.5.1
- Bump clap from 4.5.16 to 4.5.17
- remote httpbin tests, make them examples as a script
- make dependabot go in proper section in changelog
- add release-plz config to customize changelog
- cargo-machete ignore target/ directory
- Bump rustls-native-certs from 0.7.1 to 0.7.2
- Bump serde from 1.0.204 to 1.0.207
- Bump tempfile from 3.11.0 to 3.12.0
- Bump clap from 4.5.13 to 4.5.15

## [0.6.0](https://github.com/alexrudy/hyperdriver/compare/v0.5.6...v0.6.0) - 2024-08-11

### Other
- Improved main module documentation
- regularize imports for http:: crate and Body
- remove unused sevice.rs
- make the release CI pipeline named sensibly
- Adopt the release-plz action
- Merge pull request [#117](https://github.com/alexrudy/hyperdriver/pull/117) from alexrudy/feature/checkout-delayed-drop
- Merge pull request [#118](https://github.com/alexrudy/hyperdriver/pull/118) from alexrudy/feature/client-layers
- Split the client into service layers
- Remove BOut from Client Builder struct
- Rename generic parameters for HttpService impl
- Make client generic over body types
- Refine what Body does to a simpler subset
