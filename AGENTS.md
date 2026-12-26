# Git workflow

- Work in the current checkout, including `main`, unless the user requests a different branch or worktree.
- Verify your changes and commit them locally before finishing each task. No separate confirmation is needed unless the user asks to review first or hold the commit.
- Keep unrelated changes out of your commits. Push only when requested.

# Verification

- During iteration, run the affected tests with `make test-core FILTER=module_name`, `make test-gui FILTER=module_name`, or `cargo test --test suite_name`. Omit `FILTER` to run the whole target. Check that the filter matched tests.
- When agents share a checkout, coordinate Cargo runs. Have one agent run `make verify` on the combined code before handoff. It runs the full GUI-enabled suite and strict Clippy. Use `make macos-app` for packaging checks and release builds.
- Reuse the checkout's build cache. For parallel design work in separate worktrees, queue builds against a shared absolute `CARGO_TARGET_DIR` and copy each preview before the next build replaces it.
- Share relevant Context7 results across agents working on the same concept. If a provider reports an exhausted quota, tell the other agents and use installed sources and local checks for the remaining work.
