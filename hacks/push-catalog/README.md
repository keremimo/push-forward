# Push Hack Catalog

On-device installer for community `push-hack` hacks — browse and install
from your phone, no SSH or build toolchain needed. Port 7702.

The page has the look of Push Manager (dark, one blue accent). A **Back** link at the top goes to Push Manager on port 7701.

Push Hack Catalog hosts nothing itself. It reads a catalog
(`catalog/catalog.json` in this repo) that's just a list of pointers to
hacks living in **their own GitHub repos**. Each hack repo publishes its own
GitHub Releases and keeps a `release.json` at its root; the daemon fetches
that live on every install, downloads the release tarball it points at, and
extracts it. See [`catalog/ARCHITECTURE.md`](../../catalog/ARCHITECTURE.md)
for the full model and [`catalog/PUBLISHING.md`](../../catalog/PUBLISHING.md)
for how to get your own hack into the catalog.

## API

| Route | Method | Description |
|---|---|---|
| `/` | GET | Web UI — lists the catalog (name, author, live version, last-update date), Install/Update/Remove/Disable/Enable per hack (Update replaces Install when an installed hack's version is behind the catalog's), output log pane. |
| `/api/catalog` | GET | The catalog as JSON: `id`, `name`, `description`, `author`, `homepage`, `requires` from the catalog entry, plus `version` and `released_at` fetched live from each hack's own `release.json` (`null` if that hack's repo is unreachable — degrades per-entry, never fails the whole listing). Also `installed_version` (read from that hack's locally installed `hack.json`, `null` if not installed) and `update_available` (`true` when `installed_version` differs from the live `version`). |
| `/api/installed` | GET | JSON array of `{id, enabled}` for every hack currently present under `/data/push-hack/hacks/` — `enabled` reflects the init.d service's actual running state (`true` for a binary-less hack, which has nothing to disable). |
| `/api/install?id=<id>` | POST | Fetches the hack's `release.json`, downloads + extracts its release tarball, registers and starts its init.d service. Refuses `push-manager`, `push-display` and `push-catalog`: use `scripts/install.sh`. Returns `{ok, output}` (the shell output, for the log pane). |
| `/api/remove?id=<id>` | POST | Stops the service, removes it from init.d, deletes the hack's directory. A hack with `live_devices` in its `hack.json` also loses its entries in Push's browser; its plugin bundle stays (see `catalog/schema.md`). Refuses `push-manager`, `push-display` and `push-catalog`: use `scripts/uninstall.sh`. |
| `/api/disable?id=<id>` | POST | Stops the service and removes its boot-autostart links, but keeps the installed files — reversible via `/api/enable`, unlike remove. For saving CPU/RAM on a hack you want to keep around but aren't using right now. |
| `/api/enable?id=<id>` | POST | Re-adds boot-autostart links and restarts the service — the inverse of disable. Refuses `push-catalog`, which is running already. |

Only one action that changes something runs at a time: the four POST routes, `-repair`, `-suspend`, `-resume`, and the list made at start. Each holds a lock on `/data/push-hack/push-catalog.lock`. Another one waits up to 5 seconds, then stops with "Something else is running in Push Catalog.": the routes answer 409 with that text, the flags exit with code 75 (other failures: 1). The list made at start is skipped instead. Reading never waits. `scripts/install.sh` does not use the lock.

`id` is validated against `^[a-z0-9][a-z0-9-]{0,63}$` before it ever reaches
the shell.

**Other web sites:** only Push Catalog's own page can change something from a browser. `src/origin.go` checks every request that is not `GET`, `HEAD` or `OPTIONS`, with the same rule as Push Manager. A page on another host or another port gets 403 and `This request comes from another web site.` This includes the page of a hack on the same Push. Push Manager, the servers of hacks and `curl` do not send `Origin` or `Sec-Fetch-Site`, so they work as before. The check does not cover reading. There is no login: use it only in a network you trust.

## Repair after a system update

An AbletonOS update removes every hack's service from `/etc`. The hacks themselves stay in `/data/push-hack/`.

Push Catalog writes the hacks that are on to `/data/push-hack/enabled-hacks` (one id per line). Install, enable, disable and remove keep it right. If the file is missing, Push Catalog makes it at its start. It does not make it when no hack has a service any more (after a system update), or when a hack without a service has a `hack.json` that cannot be read, because then it cannot know what was on. A single hack without a service counts as on. A hack with a service is on if it starts at boot. A folder with no `hack.json` and no service is not a hack.

`push-catalog -repair` (as root) makes the service of every installed hack again, and turns on the hacks in the list. With no list, it turns on all of them and names them. It does not touch the three core hacks or hacks without a program. If one hack fails, it says so, goes on with the others and exits with an error. A hack with an unreadable `hack.json` is named and skipped. It needs no network and no running Push Catalog.

## Off and on for a system update

These are for "Prepare for update". Run them as root: `push-catalog -suspend` and `push-catalog -resume`.

`suspend` stops every hack that is on and removes its start at boot. It leaves `enabled-hacks` as it is, and makes the file first if it is missing. If it cannot make it, it stops nothing. `resume` turns on the hacks in the list.

`suspend` first adds to the list any hack that is on but not in it. It also stops a hack whose install was cut and whose old program still runs. A hack that does not stop (still running after `kill -9`) stays on. Give one of `-repair`, `-suspend` and `-resume` at a time.

Both leave the three core hacks alone. If one hack fails or does not start, they say so, go on with the others and exit with an error. Running either twice does no harm.

## Version and updates

`push-catalog -version` prints the Push Hack release this binary comes from (the `VERSION` file at the repo root).

Push Catalog is one of the three core hacks. A Push Hack update from Push Manager replaces this binary and restarts the service. It does not touch the hacks that Push Catalog installed. See the push-manager README, section "Push Hack update".

## How an install works

1. Read `settings.registry` (this hack's `hack.json`) → fetch
   `catalog/catalog.json`. In the repo the value is `${CATALOG_URL}`:
   `install.sh` fills in the address from `brand.env`. If you copy `hack.json`
   to a Push by hand, write the address in yourself.
2. Look up the requested hack's `github_repo` (or a `release_url` override,
   used by local/dev catalog entries) and fetch its `release.json`:
   `https://raw.githubusercontent.com/<github_repo>/<default_branch>/release.json`
   → `{version, download_url, released_at}`.
   Every request says `User-Agent: push-catalog/<version>`. Some sites refuse
   Python's own name.
3. Download the tarball at `download_url`; `tar -xzf` it straight into
   `/data/push-hack/hacks/` (the tarball's own `<id>/` top-level dir lands
   correctly).
4. Read the extracted `hack.json` for the binary name, generate an init.d
   service (plain `nice`-backgrounded, same pattern as the framework's own
   `install.sh` — not `start-stop-daemon`, which was found on real hardware
   to silently drop the log redirection when detaching), enable + start it.
   Its `stop` waits for the hack to exit (up to 5 s, then `SIGKILL`), so a
   restart never starts the new process while the old one holds its port.

No sha256 pin, no signing — the trust boundary is "this repo is on GitHub,
served over HTTPS, and its catalog entry was PR-reviewed once." See
`catalog/ARCHITECTURE.md` for the reasoning.

## Development

```bash
cd hacks/push-catalog && PATH=$PATH:/usr/local/go/bin make        # build
bash push-catalog.sh --self-test                                   # offline checks
bash push-catalog.sh list                                          # needs PUSH_CATALOG_REGISTRY set
```

`push-catalog.sh` is the canonical installer script — `make embed` copies
it into `src/` so `go:embed` bakes it into the binary as a single
self-contained artifact. Edit the root copy; `make build`/`build-local`
re-embed it automatically.

`daemon/` is the same program in Rust. It is not shipped yet.

Its install goes in this order. Everything is downloaded, unpacked and checked in
`/data/push-hack/catalog-tmp` first. An error up to here changes nothing. It stops if less than 1 GiB or 10,000 files would be
free on the disk: before the download, every 8 MiB and every 256 files or folders while it
unpacks, and before and while it copies a Remote Script. While it writes, it puts the data on disk
every 16 MiB: if much waits for the disk, Live's own writes wait too, for example a recording. If
more than 32 folders change, it syncs the whole disk once and not each folder. Then:

1. The id goes into `/data/push-hack/half-installed`, and the start links of the hack are removed. A hack that was on is in `enabled-hacks` before that.
2. The new files replace the old ones, but not `hack.json`. Then the Remote Script (the old one
   keeps a hidden name until the end), the init script and `enabled-hacks`.
3. `hack.json` is replaced. All is on the disk now.
4. The start links come back if the hack was on. A hack that was off stays off after an update, also if `enabled-hacks` cannot be read. The id leaves `half-installed`. The hack restarts.

A first install does step 2 in another order: the folder of the hack comes last, in one step. A hack
that is in `half-installed` and has no start link was cut in the middle. `-repair`, `-resume` and
**Enable** do not turn it on, and the page offers **Update** or **Install**. That repairs all of it.
If the cut left no Remote Script for Live, the next start of Push Catalog puts the old one back.

All of these need Docker, except
`measure.py`, which needs Linux:

```bash
make rust                                      # build/push-catalog-rust
make test-rust                                 # its tests, on this computer and on Linux
make test-compare NEW=build/push-catalog-rust  # same cases for the Go and the Rust program
test/measure.py PROGRAM                        # time, memory and processor use, 13 minutes
```

Wanted differences between the two are in `test/compare/wanted.txt`, each with a `W` number from
`plans/2026-12-23-rust-push-catalog.md`. For `make test-compare`, build with
`PUSH_HACK_VERSION=0.2.1-alpha`, the version of the saved Go program.
