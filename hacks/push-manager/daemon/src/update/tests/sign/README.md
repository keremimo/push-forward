# Signatures for tests

Made with the real minisign 2.0.1 on 2026-12-23. `sign_test.go` reads them, and the
updater in Rust must give the same answers. `cases.txt` has the list: file, signatures,
built-in keys, and the right answer.

- `test-only-release`, `test-only-spare`: Ed25519 keys (`minisign -G -E -W`).
  `test-only-slhdsa`: the new kind (`minisign -G -W`). None has a password, and
  the private halves are here on purpose. **Never use them for a release.** A normal
  build refuses them (`testOnlyKeys` in `sign.go`).
- `release`, `spare`, `other`, `legacy` (with `-l`) and `slhdsa` are signatures as
  minisign made them. `other` is the signature of `other.json`.
- In the files with `changed`, `called`, `missing`, `cut` and `empty` in the name, one thing
  was changed afterwards.

The library for Rust (`minisign-verify` 0.3.2) gave the same answer in every case, with
`allow_legacy` off and a size limit of 16 KB in front. It takes SLH-DSA keys and more text
behind the signature. `sign.go` refuses both before it calls its library, so the Rust
updater must do that too.
