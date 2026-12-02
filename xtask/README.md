# xtask (`cargo xtask`, `cargo x`)

Workspace tasks, run from the workspace root (paths are relative to the current directory).
Arguments are parsed with clap, so every command has `--help`.

```sh
cargo xtask --help
cargo x run client --help
```

## run client (`cargo x r cl`)

Builds the client and runs it from a clean folder. `r` is short for `run` and `cl` for
`client`, so `cargo x r cl` is the same as `cargo xtask run client`.

Running from `target/` mixes build output with whatever the client writes at runtime.
Copying the binary into a fresh `out/client` means every run starts clean, and the
client's working directory looks like a real install.

```sh
cargo x run client                    # release-dev build with the dev feature, runs with the dev flags
cargo x run client --final            # release build without the dev feature, runs with no flags
cargo x run client --strip-defaults   # release-dev build with the dev feature, runs with no flags
cargo x run client --pack-file tests/examples/source_to_tbpk/basic1   # dev run with another pack
```

| flag                 | what it does                                                     |
|----------------------|------------------------------------------------------------------|
| `--final`            | builds with the `release` profile and without the `dev` feature, and runs without the dev flags |
| `--strip-defaults`   | runs without the dev flags                                       |
| `--pack-file <path>` | the pack or dev directory to load, relative to the current directory. defaults to `tests/examples/source_to_tbpk/basic1`. can't be used with `--final` or `--strip-defaults` |

`run client` doesn't build modules. Use [`runbuild client`](#runbuild-client-cargo-x-rb-cl)
for a pack with module source folders.

### What it does

1. `cargo build --profile release-dev -p terobit_client --features dev`, or
   `cargo build --profile release -p terobit_client` with `--final`
2. deletes and recreates `out/client`
3. copies `bins/terobit_client/assets` to `out/client/assets` if it exists. It doesn't yet,
   so this warns every run
4. copies the built binary into `out/client`
5. runs it from `out/client` with
   `--dev --pack-file <workspace>/<pack file>`, unless `--final` or `--strip-defaults` is
   given

Exits with failure if the build or the client fails.

## runbuild client (`cargo x rb cl`)

Builds a pack's client modules, then runs the client on it like `run client`. `rb`, `br` and
`runbuild` are the same command.

```sh
cargo x rb cl --manifest tests/examples/source_to_tbpk/hello_world1/manifest.toml             # build the modules, run the dev directory
cargo x rb cl --manifest tests/examples/source_to_tbpk/hello_world1/manifest.toml --package   # build the modules and the client pack, run the pack
```

| flag                 | what it does                                                     |
|----------------------|------------------------------------------------------------------|
| `--manifest <path>`  | required, the pack's `manifest.toml`, relative to the current directory |
| `--package`          | packs the client side like `cargo x pkgen --target client` into `out/tbpk_generator` and runs that `.tbpk`, instead of the dev directory |
| `--final`            | builds the client like `run client --final`, and passes `--final` to each module's `build.py` |
| `--strip-defaults`   | runs without the dev flags                                       |

Only `[client.modules]` are built, since only the client runs. With `--final` or
`--strip-defaults` the client gets no `--pack-file`, so the modules are built but nothing
loads them, and xtask warns about it before building the client. The client doesn't load modules from a `.tbpk` yet, only from a dev directory,
so `--package` runs the pack without its modules for now.

### Module source folders

A module path in the manifest can have a source folder next to it: the same path without
`.wasm`. For `"self:main" = "modules/client/main.wasm"` that's `modules/client/main/`.

1. if the folder has a `build.py`, its old `module.wasm` is deleted and
   `python build.py` runs from inside the folder, or `python build.py --final` with `--final`
   (`python3` instead of `python` outside Windows).
   It must write `module.wasm` into the folder, which is copied over
   `modules/client/main.wasm`. A failed build stops the task
2. without the folder (or with a folder but no `build.py`, which warns), the `.wasm`
   already at the path is used. It's an error if it doesn't exist

`cargo x pkgen` does the same for each target it packs.

`tests/examples/source_to_tbpk/hello_world1` is an example (`hello_cubes1`, which renders
a grid of spinning cubes, is laid out the same way). Its client module is the Rust
SDK crate in `modules/client/main/`, a workspace member, whose `build.py` builds it for
`wasm32-unknown-unknown` with the `release-dev` profile (`release` with `--final`) and copies
the output to `module.wasm`. The built `.wasm` files are gitignored.

## pkgen

Builds `.tbpk` packs from a dev directory. It stands in for the editor's publish step until
the editor exists.

The platform takes archives, and released clients will only load archives. This turns a
`manifest.toml` and the files it lists into one client pack and one server pack, using the
same `runtime_assets` code that will read them, so the format only has one implementation.

```sh
cargo x pkgen --manifest tests/examples/source_to_tbpk/basic1/manifest.toml
```

| flag           | value                    | default                 | notes                                                     |
|----------------|--------------------------|-------------------------|-----------------------------------------------------------|
| `--manifest`   | path to `manifest.toml`  | required                | asset paths are relative to its folder                    |
| `--out`        | folder                   | `out/tbpk_generator`    | created if missing                                        |
| `--target`     | `client`, `server`, `both` | `both`                |                                                           |
| `--zstd-level` | a number, or `none`      | `ZSTD_LEVEL` (5)        | any other value changes chunk bytes and hashes, so only use it to test speed and size |
| `--chunk-size` | bytes, a power of two from 65536 to 16777216 | `DEFAULT_CHUNK_SIZE` (1 MiB) | sizes readers would reject are refused. any other value changes chunk bytes and hashes |
| `--final`      |                          | off                     | passed to each module's `build.py`                        |
| `--signing-key`| path to a 32 byte seed   | none                    | signs the packs, needs `--certificate`. without both, packs are unsigned |
| `--certificate`| path to a certificate    | none                    | the key's postcard `Certificate`, needs `--signing-key`   |

Output is `<out>/<realm_id>-<pack_version>.client.tbpk` and `.server.tbpk`. The example
above writes `out/tbpk_generator/1-1.client.tbpk` and `1-1.server.tbpk`.

### How it works

1. `PackWriter::new().with_zstd_level(...)`, then `load_manifest`, which validates the
   manifest
2. for each target, builds its modules (see [module source folders](#module-source-folders)),
   then `build_tbpk` and `write_tbpk_out`. If one target fails it's logged and the other
   still builds. The task fails if any target failed

See [building a pack](../docs/ARCHITECTURE.md#building-a-pack) for what `PackWriter`
does inside. It prints one line per pack; set `RUST_LOG=debug` (or `trace` for every
chunk) to see what the writer and chunker do.

To sign test packs, make a key with [`keygen`](#keygen) and pass it:

```sh
cargo x keygen
cargo x pkgen --manifest tests/examples/source_to_tbpk/basic1/manifest.toml \
  --signing-key out/dev_keys/dev_pack.seed --certificate out/dev_keys/dev_pack.cert
```

Packs signed this way only load in `--dev` runs of dev builds, which trust the dev root.

## keygen

Makes a **dev** signing key and certifies it with the insecure dev root, whose seed is in
the repo on purpose (`runtime_assets::pack::insecure_dev_root`). It never certifies with any
other root: real signing keys are certified offline with the real root key.

```sh
cargo x keygen                       # out/dev_keys/dev_pack.seed and .cert
cargo x keygen --purpose license     # out/dev_keys/dev_license.seed and .cert
```

| flag        | value                 | default         | notes                                              |
|-------------|-----------------------|-----------------|----------------------------------------------------|
| `--purpose` | `pack`, `license`     | `pack`          | what the key may sign                              |
| `--out`     | folder                | `out/dev_keys`  | created if missing                                 |
| `--name`    | file name, no path    | `dev_<purpose>` | writes `<name>.seed` and `<name>.cert`             |
| `--root`    | path to a 32 byte seed | the dev root   | refused unless it is the dev root                  |

The seed file is the raw 32 byte ed25519 seed and the certificate is the postcard
`Certificate`. Both are created owner-only (`0600`) on Unix, and existing files are never
overwritten. The seed is never printed.

## regen

Writes example dev directories full of generated files, for testing and benchmarking
`cargo x pkgen` and the chunker on packs bigger than the hand-made examples.

```sh
cargo x regen                                  # every type at its default count
cargo x regen --type mix --count 500 --auto    # one example, then pack it
cargo x regen --type random --min 1 --max 65536 --entropy med
```

| flag        | value                                                      | default            |
|-------------|------------------------------------------------------------|--------------------|
| `--type`    | `xsmall`, `small`, `large`, `xlarge`, `mix`, `xmix`, `random` | all of them     |
| `--count`   | files per side, shared files count for both. Needs `--type` | per type, below   |
| `--min`     | smallest file in bytes, `--type random` only               | 1                  |
| `--max`     | largest file in bytes, `--type random` only                | 1 MiB              |
| `--entropy` | `low`, `med`, `high`: how well the files compress          | `high`             |
| `--auto`    | pack each example like `cargo x pkgen` afterwards          | off                |

| type     | file sizes                 | default count |
|----------|----------------------------|---------------|
| `xsmall` | 1 - 64 B                   | 500           |
| `small`  | 65 B - 4 KiB               | 250           |
| `large`  | 256 KiB + 1 B - 4 MiB      | 25            |
| `xlarge` | 8 - 16 MiB                 | 25            |
| `mix`    | `small` and `large`        | 100           |
| `xmix`   | every class above          | 100           |
| `random` | `--min` to `--max`         | 50            |

Examples go to `tests/examples/source_to_tbpk/generated/<name>/`, which is gitignored.
The name comes from the settings (like `mix_100` or `small_250_low`), so the same settings
always map to the same folder. An example that already exists is skipped, so delete its
folder to regenerate it. With `--auto`, packs go to `out/tbpk_generator/<name>/`. If any
example fails, the rest still run and the task exits with failure.

### How it works

- about half the files are shared (`[assets]`), the rest are split between
  `[client.assets]` and `[server.assets]`, 20 files per folder
- file bytes come from a blake3 stream keyed by the example's settings and the file's
  path, so the same settings always produce the same files. The key is still
  `terobit example_generator` from before regen moved into xtask, so old examples match
- each example is written to `<name>.tmp` and renamed when it's done, so a half-written
  example is never mistaken for a finished one

## check (`cargo x check`)

What CI checks before a PR can land, run locally before pushing. Stops at the first check
that fails, and exits with failure.

```sh
cargo x check
```

1. the version check (`.github/workflows/version.yml`): fetches `origin/main` and fails if
   the `[workspace.package]` version in `Cargo.toml` is the same as `main`'s. If the fetch
   fails (offline) it warns and compares against the last fetched `main`
2. CI's `check` job (`.github/workflows/ci.yml`): `cargo +nightly fmt --all --check`, then
   `cargo check --workspace --all-targets --profile ci`. Needs the nightly toolchain's
   rustfmt, since `rustfmt.toml` uses unstable options. Each logs one line when it passes,
   and cargo's whole output (the format diff, the compile errors) when it fails
3. CI's `test` job: `cargo nextest run --workspace --no-tests=pass --no-fail-fast
   --cargo-profile ci`, then `cargo nextest run -p client_dev --features dev --no-fail-fast
   --cargo-profile ci`. Needs `cargo-nextest` installed. Each run logs only its counts
   (`725 tests passed, 4 skipped`), and on failure the names of the failed tests; if it
   never got to the tests (a build error), cargo's whole output

4. CI's `examples` job: for `hello_world1`, `hello_cubes1` and `physics_cubes1`,
   `cargo x rb cl --manifest tests/examples/source_to_tbpk/<example>/manifest.toml
   --run-for 10`, failing if the client exits before 10 seconds. Logs one line per example,
   or the run's whole output if it fails. They run one after another, each opening a
   window for 10 seconds; CI runs them in parallel with no display (`xvfb-run`)

## TODO

- [x] build SDK modules and copy them into their pack before running (`cargo x rb cl`)
- [ ] the client loads 0 modules from a `.tbpk`, so `rb cl --package` runs without them
- [ ] pass extra arguments through to the client (`cargo x run client -- --some-flag`)
- [ ] create `bins/terobit_client/assets` or drop step 3
- [ ] regen: rewrite it, its module doc says so (C7)
- [ ] regen: add a size class between 4 KiB and 256 KiB. Those are the files that share
  small-file chunks, and only `--type random` makes them now (C7)
- [ ] pkgen: load a signing key and certificate, pass them with `with_signer` (F2)
- [ ] pkgen: after writing, read the pack back and compare every file, once the reader
  exists (F1)
- [ ] pkgen: `--chunk-size` for testing, once the writer supports it (F10)
