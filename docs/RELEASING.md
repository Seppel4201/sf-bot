# Releasing

1. Set the version in `Cargo.toml`, run `cargo check` so that `Cargo.lock` follows, write what is new into
   `CHANGELOG.md` under `## X.Y.Z` (what waits under `## Unreleased` moves there), and bring that to `main`. The program shows this text when it offers the update.
2. Tag that commit: `git tag vX.Y.Z` and `git push origin vX.Y.Z`.
3. `.github/workflows/release.yml` tests and builds for Windows, macOS (both kinds of processors) and Linux, starts each
   program once with `--version` and `--self-test`, and makes a release with `SHA256SUMS.txt`. It stops if the tag and the version differ or the notes are missing.
   The release starts with Windows and Linux. The Mac files follow in the same run once GitHub has a Mac free. If it
   gave up waiting, run the failed jobs of that run again.

The updater in the program looks for these releases. It needs the tag `vX.Y.Z` with a higher number than the program
has, the file names of `release.yml` and `SHA256SUMS.txt`. Drafts and pre-releases are not offered.

If a build fails, no release is made. Fix it and use the next number, tags are never moved.

## Signing for Windows

Nothing is signed yet, so SmartScreen warns and a new file has no reputation with Microsoft Defender. Every build is a
new file. If Defender takes one for malware by mistake, report the exact file at
<https://www.microsoft.com/wdsi/filesubmission> as a software developer.

With a certificate, for example from Azure Artifact Signing or SignPath (free for open source), `release.yml` gets one
more step between the build and the start test of the Windows job. Keys belong into the secrets of the repository:

    signtool sign /fd SHA256 /tr <timestamp server of the issuer> /td SHA256 <certificate options> sf-bot.exe
    signtool verify /pa sf-bot.exe

## Protection

The rules are in `docs/rulesets/`. To switch one on, open **Settings > Rules > Rulesets > New ruleset > Import a
ruleset** and pick the file. The page **Rulesets** shows which ones are active.

First step:

- `main.json`: no force push and no deletion of `main`
- `release-tags.json`: tags `v*` can be neither moved nor deleted

Later, when the first features have settled and the checks pass on all three systems, `main` also gets:

- changes only through a pull request
- these checks must pass: `test (ubuntu-latest)`, `test (macos-latest)`, `test (windows-latest)`

In the settings of the repository: private vulnerability reporting on, default permission of the workflow token read-only.
