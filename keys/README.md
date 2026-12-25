# Keys for updates

Push Manager installs an update only if we signed it with one of the keys in
this folder. The keys are built into the program. There are no keys here yet, so
the builds of today refuse every update.

- Here are **public** keys only: one `<name>.pub` file per key, as minisign writes
  it. The second line is the key. There will be two: *release* and *spare*.
- **Never put a private key (`.key`) or a password here**, or anywhere else in
  this repo. Git ignores `*.key`, but that is only a safety net.
- The keys are minisign keys of the kind **Ed25519**. minisign 2 makes another kind
  if you leave out `-E`: `minisign -G -E`.
- After a change here, build `push-manager` again and commit it too.
  `push-manager -release-keys` prints the numbers of the keys in a build.

## What is signed

`manifest.json` of a release, the one beside the archive. It has the SHA-256 of the
archive and of every file in it. For each key that signs there is one more file in
the release:

```
manifest.json.<number of the key>.minisig
```

The number is 16 characters long, as `push-manager -release-keys` prints it. One good
signature from a key in the program is enough. Only the hashed format of minisign
(`ED`) counts, which is what minisign makes unless you give it `-l`.

`scripts/sign-release.sh` makes these files, see `docs/scripts.md`. It signs with
`~/.minisign/minisign.key`, or with the key files you give it.

## Test keys

The keys in `hacks/push-manager/daemon/src/update/tests/sign/` are for tests. Their
private halves are in the repo, so everybody can sign with them. A normal build
refuses them, and a test fails if one of them is in this folder. Only a bench build
(version ends in `-bench`) can use them. See `hacks/push-manager/README.md`, "Bench
test without GitHub".

Why it is made this way: `plans/2026-12-23-own-identity.md`, "Signing".
