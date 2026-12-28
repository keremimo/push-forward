# Publishing a hack to Push Catalog

This is the step-by-step for getting your hack installable via `push-catalog`
on any Push. For the field reference, see [`schema.md`](schema.md); for why
the model looks like this, see [`ARCHITECTURE.md`](ARCHITECTURE.md).

Your hack lives in **your own GitHub repo** — this repo only carries a
pointer to it (`catalog/catalog.json`). You keep full control of your code,
your releases, and your version cadence.

## 1. Repo layout

At minimum:
```
your-repo/
  hack.json     # standard framework metadata: id, name, version, port, binary, enabled, ...
  Cargo.toml    # builds for x86_64-unknown-linux-musl (Push 3 Standalone is x86-64)
  src/ …
```
`hack.json`'s `version` is what you bump for each release, and what the
release workflow below checks your git tag against.

## 2. Add the release workflow

Add `.github/workflows/release.yml`, triggered on `v*` tags, that:

1. Checks the pushed tag (`vX.Y.Z`) matches `hack.json`'s `version` — fail
   fast if you forgot to bump it.
2. Builds the binary for Linux on x86-64, **statically linked**:
   ```bash
   rustup target add x86_64-unknown-linux-musl
   cargo build --locked --release --target x86_64-unknown-linux-musl
   ```
   A binary that is linked to the runner's own C library builds fine, but does not start on Push 3 (`No such file or
   directory`, or a too old glibc: the Push has 2.35). Let the workflow check it, and fail if not:
   `file <id> | grep -Eq "static(ally|-pie) linked"`. In Go the same needs `CGO_ENABLED=0`.
3. Copies `hack.json` (and any other runtime files — `remote-script/`, data
   files, etc.) into `dist/<id>/` alongside the binary.
4. Packages it: `tar -czf <id>.tar.gz -C dist <id>/` — the tarball's single
   top-level entry must be `<id>/`, matching your hack's id.
5. Creates a GitHub Release for the tag with `<id>.tar.gz` as the asset
   (e.g. `softprops/action-gh-release`).
6. Commits an updated `release.json` back to your default branch:
   ```json
   {
     "version": "X.Y.Z",
     "download_url": "https://github.com/<you>/<repo>/releases/download/vX.Y.Z/<id>.tar.gz",
     "released_at": "2026-08-28T13:39:00Z"
   }
   ```
   `released_at` (ISO 8601 UTC, e.g. `date -u +%Y-%m-%dT%H:%M:%SZ` at build
   time) is optional but recommended — it drives the "last updated" date the
   catalog's web UI shows for your hack.

[`federico-pepe/push-hack-keyboard-visualizer`](https://github.com/federico-pepe/push-hack-keyboard-visualizer)
has a working example of this workflow — copy it as a starting point.

### If your hack has C code

The musl target links C code statically too: the crate `cc` needs `musl-gcc` for it (`apt-get install musl-tools`).

A hack in Go with cgo links with `-tags netgo,osusergo -ldflags "-linkmode external -extldflags -static"`, in a Debian
container for amd64. [`rgeissen/push-hack-stacks`](https://github.com/rgeissen/push-hack-stacks) has a working workflow.

## 3. Cut your first release

```bash
git tag v0.1.0
git push origin v0.1.0
```
The workflow builds, releases, and updates `release.json` for you. Verify:
```bash
curl -s https://raw.githubusercontent.com/<you>/<repo>/main/release.json
```

## 4. Open the catalog PR

Add one entry to this repo's `catalog/catalog.json`:
```jsonc
{
  "id": "your-hack",
  "name": "Your Hack",
  "description": "One line, shown in the list.",
  "author": "you",
  "homepage": "https://github.com/you/your-hack",
  "github_repo": "you/your-hack",
  "default_branch": "main",
  "asset_name": "your-hack.tar.gz",
  "requires": []          // optional: other hack ids that must already be installed
}
```
Open a PR here with just that entry. A maintainer reviews and merges — the
review is one-time; every future release you tag is picked up automatically,
since the store always fetches your `release.json` live, not a version
pinned in the catalog.

## Updating later

Just cut a new tag in your own repo (step 3) — no catalog PR needed, no
review needed, unless you're also changing `github_repo`, `default_branch`,
or `asset_name`.
