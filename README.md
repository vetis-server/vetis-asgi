# vetis-asgi

[![Crates.io downloads](https://img.shields.io/crates/d/vetis-asgi)](https://crates.io/crates/vetis-asgi) [![crates.io](https://img.shields.io/crates/v/vetis-asgi?style=flat-square)](https://crates.io/crates/vetis-asgi) [![Build Status](https://github.com/vetis-server/vetis-asgi/actions/workflows/rust.yml/badge.svg?event=push)](https://github.com/vetis-server/vetis-asgi/actions/workflows/rust.yml) ![Crates.io MSRV](https://img.shields.io/crates/msrv/vetis-asgi) [![Documentation](https://docs.rs/vetis-asgi/badge.svg)](https://docs.rs/vetis-asgi/latest/vetis-asgi) [![MIT licensed](https://img.shields.io/badge/license-MIT-blue.svg)](https://github.com/vetis-server/vetis-asgi/blob/main/LICENSE.md)  [![codecov](https://codecov.io/gh/vetis-server/vetis-asgi/graph/badge.svg?token=T0HSBAPVSI)](https://codecov.io/gh/vetis-server/vetis-asgi)

vetis-asgi adds ASGI support to your vetis server!

## Installation

Add this to your `Cargo.toml`:

```toml
[dependencies]
vetis-asgi = "0.1.0"
```

## Using API

```rust,ignore
AsgiHook::builder()
  .matcher(PathMatcher::new(
      PathMatcherConfig::builder()
          .add_path("/*")
          .build()?,
  ))
  .directory(".")
  .application("main:app")
  .build()?;
```

## vetis.yaml

```yaml
name: "asgi"
matcher:
  type: "path"
  paths:
    - "/*"
directory: "."
application: "main:app"
```

### Configuration Options

- **matcher**: If set, this hook will be only called if request meet the criteria defined by him, otherwise, all requests will call this hook (optional)
- **directory**: Path to where application sources are
- **application**: Set the application entry point with module and function, e.g. main:app

### Feature Flags

Choose the appropriate runtime feature for your project:

- `runtime-tokio` (default): Use with Tokio runtime

## License

Licensed under either of

- Apache License, Version 2.0
  (LICENSE-APACHE or <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license
  (LICENSE-MIT or <https://opensource.org/licenses/MIT>)

at your option.

## Author

Rogerio Pereira Araujo <rogerio.araujo@gmail.com>
