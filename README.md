# Terobit
The engine repo for the Terobit project. This does NOT contain the website. That is hosted on a separate repo for security reasons.

## Getting started

You need [rustup](https://rustup.rs). The first build downloads the toolchain targets listed in [rust-toolchain.toml](rust-toolchain.toml).

Then, from the repo root:

```sh
cargo test --workspace   # run the tests
```

Run `cargo fmt --all` before pushing.

## Layout
Here is the outline of the layout for the project:

<details>
<summary>Click here to expand</summary>

### /.cargo
Contains the cargo config in [config.toml](.cargo/config.toml).

### /.github
Contains the dependabot config and CODEOWNERS.

### /bins
Contains binaries for the repo. See [binaries](#binaries).

### /crates
Contains the crates for the repo (empty during the rewrite). `/crates/runtime` holds crates any binary can use, and `/crates/{BINARY}` (like `/crates/client`) holds crates that belong to one binary. It is best practice to split binaries into many small, independent crates.

### /out
A temporary directory for build outputs (gitignored).

### /.gitignore
Gitignore.

### /Cargo.lock
The cargo lock file.

### /Cargo.toml
Contains definition and dependencies for the workspace.

### /CONVENTIONS.md
Contains conventions and rules for editing the project.

### /LICENSE
Contains the **source available** license for the project.

### /README.md
This file.

### /rust-toolchain.toml
Contains build targets for the project.

</details>

## Binaries

### Client (terobit-client)
Runs and parses .client.tbpk files. Not started. See [README](bins/terobit-client/README.md).

### Editor (terobit-editor)
Runs, parses, edits, and creates .tbpk files. The main editing suite for Terobit realms. Not started. See [README](bins/terobit-editor/README.md).

### Server (terobit-server)
Runs .server.tbpk files, and handles client connections for realm servers. Not started. See [README](bins/terobit-server/README.md).

## Editing
For those who edit this repo, please read [CONVENTIONS](CONVENTIONS.md) to read about rules and conventions set in place.

## License

This repository is **source-available, not open source**. You're welcome to read the code, but you may not use, copy, modify, or redistribute it for any purpose without explicit written permission. See [LICENSE](LICENSE) for details.

For permission requests, contact [contact@terobit.io](mailto:contact@terobit.io).
