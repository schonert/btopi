# Working on btopi

## Versioning

Include a version bump with each set of app or packaging changes. Update `package.version` in `Cargo.toml` and the `btopi` package version in `Cargo.lock`. Use the next patch version for fixes and small improvements unless a larger bump is requested.

Run `cargo test --locked` before pushing to `main`. The release workflow reads the version from `Cargo.toml` and publishes each version once.
