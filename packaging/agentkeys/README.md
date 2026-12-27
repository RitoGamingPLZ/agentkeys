# Releasing agentkeys

## What happens on every commit

`ci.yml` runs on pull requests and other branches. On `main`,
`app-release.yml` runs the same checks, builds the files on Windows, macOS and
Linux, installs and starts them (`smoke.py`), and publishes release
`app-v0.1.<run number>` with `SHA256SUMS` and build provenance. It then commits
the new `Casks/agentkeys.rb` and `bucket/agentkeys.json` to `main`. The version
is set only inside the build. No secrets are needed.

A number can be missing: when files in `.github/workflows` change on main while
an older run still builds, GitHub does not let that run release its commit. It
ends without a release, and the newer run releases its changes too.

`release.yml` and `nix.yml` are mcp-warden's own publishing workflows. They are
switched off outside `ermoluk/mcp-warden`.

The cask is at the repository root and the Scoop manifest in `bucket/`, so this
one repository is both the Homebrew tap and the Scoop bucket. The repository
must be **public**, or downloads, release update checks, taps and attestations
do not work.

## Going live (once)

1. Choose `owner/name`, then run `sh packaging/agentkeys/set-repo.sh owner/name`
   and commit the change. Also update `REPO` and `REPO_URL` in
   `broker/src/update.rs` so release update checks point to your fork.
2. Create the public GitHub repository. Do not add files to it on GitHub.
3. In Settings > Actions > General, allow Actions. If an organization limits
   `GITHUB_TOKEN`, allow read and write permissions for workflows.
4. Do not protect `main` against pushes from GitHub Actions: the release pushes
   the cask and manifest.
5. Push the branch as `main`: `git push <remote> agentkeys:main`. Do not push
   upstream's `v*` tags.

## winget (not live yet)

winget has its own central repository, so `winget install` works only after
Microsoft has merged a pull request there. Not every commit goes to winget.

Each release run keeps the filled-in manifests as the workflow artifact
`winget`. `ci.yml` checks them on every pull request (`check-winget.sh`,
Microsoft's schemas, and `winget validate` where the runner has winget).

**By workflow (optional).** Add the repository secret `WINGET_TOKEN`, a
classic GitHub token with the `public_repo` scope (wingetcreate does not
support fine-grained ones) of an account that can fork
`microsoft/winget-pkgs`. Then run `app-release` by hand on `main` and tick
`winget`. It makes a new release and sends that one with Microsoft's
`wingetcreate`. Without the tick nothing is sent; without the secret the job
says so and ends. A failure there never fails the release.

**By hand.** Download the manifests of a release, or make them again:

```bash
gh release download app-v0.1.N -R owner/name -p SHA256SUMS
WINGET_OUT=winget-out sh packaging/agentkeys/render.sh 0.1.N SHA256SUMS owner/name /tmp/unused
```

Check with `winget validate winget-out`, then open a pull request to
[microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs) with the
files in `manifests/<first letter>/<owner>/agentkeys/0.1.N/`, or use
`wingetcreate submit winget-out`.

The builds are not code signed, and the manifest says so. Microsoft's checks
may reject an unsigned installer.

## Signing (not set up yet)

- **Now:** Windows files are unsigned. The Mac app is ad-hoc signed
  (`signing-identity = "-"` in `app/Cargo.toml`), which Apple
  silicon needs to run it at all. It is not notarized.
- **macOS later:** an Apple Developer ID. Store `APPLE_CERTIFICATE`,
  `APPLE_CERTIFICATE_PASSWORD`, `APPLE_ID`, `APPLE_PASSWORD` (app password)
  and `APPLE_TEAM_ID` as secrets, pass them as `env` to the step
  "Build (macOS)" in `app-release.yml`, and set `signing-identity` to the
  certificate's name. Then remove the `caveats` text in `render.sh`.
- **Windows later:** a code signing certificate or a signing service. Set
  `sign-command` under `[package.metadata.packager.windows]` in
  `app/Cargo.toml` and give the step
  "Build (Windows)" what the command needs.
- Put the secrets in a GitHub environment that only `main` can use.
- Then update the Install text in both READMEs.
