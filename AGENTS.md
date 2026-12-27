# Git workflow

- Always work on a dedicated branch for each task. Never commit directly to `main`.
- When using multiple sub-agents, give each its own branch and Git worktree.
- Follow Conventional Commits and Conventional Branch naming.
- Verify changes and commit locally before finishing. Keep unrelated changes out. Push only when requested.

# Releases and changelog

- Follow Semantic Versioning (SemVer).
- Maintain `CHANGELOG.md` in the repository root using Keep a Changelog. Record notable changes under `[Unreleased]`.

# Coding conventions

- Follow idiomatic Rust and existing project patterns. Prefer borrowing, narrow visibility, early returns and descriptive names.
- Use enums for distinct states, `Option` for absence and `Result` for recoverable errors.
- Keep core logic independent of the GUI. Separate rendering, state and business logic.
- Minimize lock scopes, preserve lock ordering and support cancellation.
- Avoid unnecessary cloning, allocations, repeated computation and disk I/O.
- Reuse existing UI components, styles and layout constants.
- Preserve settings compatibility. Never expose credentials in logs.
- Comment non-obvious decisions and invariants. Avoid redundant comments.

# Verification

- Add regression tests for bug fixes. Prefer deterministic tests, isolated fixtures and mocked network requests.
- Run affected tests with `make test-core FILTER=module`, `make test-gui FILTER=module` or `cargo test --test suite`. Confirm filters match.
- Run `make verify` before handoff. Use `make macos-app` for packaging checks.
- Coordinate shared Cargo builds and reuse build caches. Share relevant Context7 results across agents.
