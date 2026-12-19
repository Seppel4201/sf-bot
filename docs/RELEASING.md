# Releasing

1. Set the version in `Cargo.toml`, run `cargo check` so that `Cargo.lock` follows, and merge that through a pull request.
2. Tag the merge commit: `git tag v0.1.0` and `git push origin v0.1.0`.
3. `.github/workflows/release.yml` tests and builds for Windows, macOS (both kinds of processors) and Linux, starts each
   program once with `--version` and `--self-test`, and makes a release with `SHA256SUMS.txt`.

If a build fails, no release is made. Fix it and use the next number, tags are never moved.

## Protection

`main`:

- changes only through a pull request
- these checks must pass: `test (ubuntu-latest)`, `test (macos-latest)`, `test (windows-latest)`
- no force push, no deletion

Tags `v*`: no update, no deletion.

In the settings of the repository: private vulnerability reporting on, default permission of the workflow token read-only.
