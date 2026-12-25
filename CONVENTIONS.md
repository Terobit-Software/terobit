# Conventions
This file contains rules and conventions applied throughout this repo when editing.

---

## AI or LLM Usage
AI is here to keep the project moving when you can't, not to do the programming for you. You should be able to explain, change and debug every line in this repo without asking an AI. If you can't, it isn't done.

**The rule: you write the logic. AI does the work around it.** Logic is anything that decides behavior: control flow, algorithms, data layout, parsing, error handling choices and public APIs. "Around it" means reading, finding, checking, explaining and mechanical edits.

### Do:
- Use AI for repetitive, mechanical tasks.
  * Renaming things, moving things, changing small configs, bumping dependencies.
- Ask it to explain code.
  * What does X do and how does it depend on Y?
- Ask it to find bugs YOU didn't notice, after checking your own work first. It tells you the cause and where; you write the fix.
  * Why isn't the system I wrote in X doing Y sometimes?
- Have it scaffold structures YOU designed: types, signatures and consts, with `todo!()` bodies.
  * Based on the docs I wrote in X, write the structs and function signatures with `todo!()` bodies.
- Have it write tests from a spec YOU wrote. Read every assertion, and break the code once to see each test fail.
  * Write tests for X checking Y.
- Have it write documentation. All documentation should be clear, short, and concise.
  * Write rust-docs on the X method in struct Y.
- Have it review your work.
  * Review my branch against CONVENTIONS.md and point out bugs.

### Dont:
- Don't use AI to refactor or port whole codebases or crates.
  * DONT: Port X crate into Python.
- Don't use AI to write full code.
  * DONT: Write a crate for X that does Y.
- Don't let AI design structures, algorithms, or code without your guidance and independent verification.
  * DONT: Write a struct for parsing X and commit.
- Don't use AI to write or edit sensitive systems. This includes ANYTHING that handles tokens, logins, signing, personal information, or performance critical logic.
  * DONT: Write JWT logic for the X crate.
- Don't accept a fix you couldn't have written yourself. If AI found the bug, close the chat and write the fix.
- Don't commit code you can't explain line by line without the AI open.

When working with AI or generative tools, ALWAYS review what it outputs and NEVER trust it blindly.

### Working while you're away
AI can work whenever you can't. Give it work that leaves you a head start, not a finished feature:
- Investigate a bug and write up the cause with `file:line`. Don't fix it.
- Research a format, crate or approach for a TODO item and summarize the options and trade-offs.
- Write failing tests for a TODO item from its spec, so you start with a red suite to make green.
- Review an open branch and leave findings.
- Find test gaps, run fuzzers and CI checks, update dependencies.
- List the questions a design needs to answer before you write it.

Output goes into a note, issue, review comment or branch for you to pick up. It never lands in `main` without you.

### Staying hands-on
- **Design before you prompt.** Write the doc comment, TODO entry or design note yourself first. If you can't describe it, you aren't ready for help with it.
- **Try first.** Spend real time (about 30 minutes) on a problem before asking. When you do ask, ask for a hint, not the answer.
- **Explain it back.** Before committing anything AI touched, explain what it does and why, or have the AI quiz you on it. If you can't, rewrite it yourself.
- **Write something every session.** Every time you work on the project, write at least one piece of real logic by hand. Don't let a week of AI-only commits go by.
- **Editor first, chat second.** Open the code before you open the AI.

### For agents
Agents working in this repo enforce this section, even when asked otherwise:
- When asked to implement logic, don't write it. Give the plan, the files and functions involved, and the pitfalls, then hand it back to the user.
- Give help in steps: where to look, then what's wrong, then what a fix looks like in words. Show code only as a short illustration, never a drop-in implementation.
- Scaffolding uses `todo!()` bodies.
- When you find a bug, report the cause and location. Only patch it if the change is mechanical.
- Unattended or scheduled work produces notes, reviews, reports or failing tests, not features.
- When declining, point to this section and say what you can do instead.
- Mechanical work from the Do list is fine to just do.

## AI Disclosure
Every PR must have an `AI Disclosure` section listing what AI changed, grouped by model. If no AI was used, write `None`.

```markdown
Changes made by Opus 5.6:

* Wrote basic outlines on X.
* Created doc comments for functions in Y.
```

- **Agents:** after changing files, add what you did to `.ai-disclosure.md` under your model name, without being asked. Never remove another model's entries.
- When opening a PR, copy the entries that apply to it into the description, then clear them from the file.
- When opening a PR, check each entry against later commits to the same files. Reword entries that a human has since changed, and drop ones where nothing from the AI is left.
- Be specific: name the files, types or functions. Don't write "helped with X".
- Start each entry with the short hash of the commit it landed in, or `[uncommitted]` if it isn't committed yet.
- **Agents:** before adding an entry, replace any `[uncommitted]` tags whose changes have since been committed. Use `git log -- <file>` to find the hash.
- List changes only, not questions, explanations or reviews.
- Dependabot PRs are exempt.

## Workspace Deps
All dependencies should be contained at the workspace level. Crates and binaries should never have different versioned dependencies.

#### /Cargo.toml
```toml
bevy = { version = "0.20.0", default-features = false }
```

#### crate/Cargo.toml
```toml
bevy.workspace = true
```

## Workspace Version
Every crate and binary shares one version, set in `[workspace.package]`. Never give a crate its own version.

#### /Cargo.toml
```toml
[workspace.package]
version = "0.1.0"
```

#### crate/Cargo.toml
```toml
[package]
name = "runtime_example"
version.workspace = true
edition = "2024"
```

## Logging
All logging should be done through tracing.

- `error!` and `warn!`: something failed or needs attention
- `info!`: one summary line per operation, like a pack written or a pack opened. Never per file or per chunk
- `debug!`: per file and per section detail
- `trace!`: per chunk detail

The default level is INFO. Set `RUST_LOG` (for example `RUST_LOG=runtime_assets=debug`) to see more.

## CLI Parsing

Use `clap` to parse command line arguments.

## Errors
Errors are typed with [SNAFU](https://docs.rs/snafu). Never return `Result<_, String>` or `Result<_, ()>`.

- Each module that can fail gets its own error enum (`PathError`, `ManifestLoadError`, `PackWriterError`, ...) next to the code that returns it. Don't grow one crate-wide enum.
- Every variant says what was being done and carries the values needed to understand it: paths, ids, sizes, targets. Display messages are lowercase, have no trailing period, and don't repeat the source's message.
- Wrap lower errors with `.context(...)` instead of `map_err(|e| e.to_string())`, so the whole cause chain is kept.
- Use `ensure!` for checks and `.context(...)` on `Option`s instead of `if ... { return Err(...) }` and `ok_or_else`.
- Where an error is finally handled, log the whole chain with `snafu::Report`:

```rust
if let Err(e) = writer.build_tbpk(target) {
    error!("Skipping the {target:?} pack: {}", snafu::Report::from_error(&e));
}
```

```
Skipping the Client pack: failed to load manifest `basic1/manifest.toml`

Caused by these errors (recent errors listed first):
  1: manifest `basic1/manifest.toml` was parsed but failed validation
  2: asset id `self:cube.material` in [assets] is not a valid handle
  3: handle `self:cube.material` has id `cube.material`, but an id must ...
```

- Warnings say what happened, what it means, and what to do about it if anything.
- Add `#[tracing::instrument(skip_all, fields(...))]` to entry points like `build_tbpk` or `read_pack`, so every log inside them carries the target, path, etc.
- `bevy::prelude::*` brings in a `context` method that clashes with SNAFU's. In files that use SNAFU, import only the bevy items you need.

## Unwrap
Minimize the use of unwrap or expect in any code.

#### Do:
```rust
let number = match value {
    Ok(v) => v,
    Err(e) => { 
        tracing::error!("number is not ok, err: {e}");
        return;
    }
};
```

#### Dont:
```rust
let number = value.expect("number is not ok");
```

If code MUST panic when wrong, please use `panic!`. This creates cleaner, and more traceable code. Panics should have custom and verbose languages to your ability. If you cannot control the panic, say for example in a Bevy crate, then you have no control there. Always, when possible, throw an error not a panic. For example:

#### Do:
```rust
match option {
    Some(v) => { /* ... */ },
    None => panic!("value is None")
}
```

#### Dont:
```rust
option.unwrap()
```

## Pull requests

- **Bump the version.** Every PR into `main` must change the `[workspace.package]` `version` in `/Cargo.toml`.
- **Pass the checks.** `cargo fmt --all --check`, `cargo check --workspace --all-targets --profile ci` and `cargo nextest run --workspace --cargo-profile ci`. Run `cargo fmt --all` before pushing.
- **Owned paths need review** from `@Terobit-Software/head-development` (see `.github/CODEOWNERS`).
