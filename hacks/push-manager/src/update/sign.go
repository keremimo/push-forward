package update

// sign.go -- is this manifest signed by a key that is built into this program?
//
// Signature covers bytes of loose manifest.json. Manifest has hash of all else.
// minisign, Ed25519, hashed format only. How we make and keep keys: keys/README.md.
// Every doubt = refused. No setting, file or header can change that.

import (
	"bytes"
	"encoding/base64"
	"encoding/binary"
	"errors"
	"fmt"
	"strings"

	minisign "github.com/jedisct1/go-minisign"
)

// Users see these.
var (
	ErrNotSigned = errors.New("This update is not signed by us, so it was not installed. Nothing was changed.")
	ErrOlder     = errors.New("This update is older than one this Push has seen. Nothing was changed.")
)

// PublicKey is one minisign public key.
type PublicKey = minisign.PublicKey

// Set by Makefile: public keys, space between. First from keys/*.pub. Second only
// for bench builds, and only they read it. Empty: every update is refused.
var releaseKeys, benchKeys string

// Private halves of these are in testdata/sign: everybody has them.
var testOnlyKeys = []string{
	"RWSNQdUYI/UztobgALmW+YpxMHn9b7BS3GXKW/rENfpmy9CNskB1CNbq",
	"RWT1QLF3Vnevn3M2xzZbNTKLyBLW2GE/HtkQGMKYr+CsyEz/O5kVhnhP",
}

const maxSignature = 16 << 10 // both comments at their longest fit

// Bench reports whether version is of a bench build: own address, own key,
// own releases. Never published.
func Bench(version string) bool { return strings.HasSuffix(version, "-bench") }

// BuiltInKeys returns the keys this build trusts. Error: none.
func BuiltInKeys(version string) ([]PublicKey, error) {
	if Bench(version) {
		return ParseKeys(benchKeys)
	}
	keys, err := ParseKeys(releaseKeys)
	if err != nil {
		return nil, err
	}
	for _, line := range testOnlyKeys {
		test, err := minisign.NewPublicKey(line)
		if err != nil {
			return nil, err
		}
		for _, k := range keys {
			if k.PublicKey == test.PublicKey {
				return nil, fmt.Errorf("key %s is for tests only", KeyNumber(k))
			}
		}
	}
	return keys, nil
}

// ParseKeys reads public keys with space between. One bad key: error, and no keys.
func ParseKeys(list string) ([]PublicKey, error) {
	var keys []PublicKey
	for _, s := range strings.Fields(list) {
		k, err := minisign.NewPublicKey(s)
		if err != nil || !isEd25519(k) {
			return nil, fmt.Errorf("built-in key %q is not a minisign Ed25519 key", s)
		}
		keys = append(keys, k)
	}
	return keys, nil
}

func isEd25519(k PublicKey) bool { return string(k.SignatureAlgorithm[:]) == "Ed" }

// KeyNumber is the number of a key as minisign prints it, always 16 characters.
func KeyNumber(k PublicKey) string {
	return fmt.Sprintf("%016X", binary.LittleEndian.Uint64(k.KeyId[:]))
}

// signatureAsset: file in the release with the signature by k.
func signatureAsset(k PublicKey) string { return manifestAsset + "." + KeyNumber(k) + ".minisig" }

// Verify looks for one good signature of manifest by one of keys, and returns
// the number of that key. Anything else: ErrNotSigned.
func Verify(manifest []byte, sigs [][]byte, keys []PublicKey) (keyID string, err error) {
	for _, file := range sigs {
		sig, err := decodeSignature(file)
		if err != nil {
			continue
		}
		for _, k := range keys {
			if !isEd25519(k) || k.KeyId != sig.KeyId {
				continue
			}
			// checks file and trusted comment
			if ok, err := k.Verify(manifest, sig); ok && err == nil {
				return KeyNumber(k), nil
			}
		}
	}
	return "", ErrNotSigned
}

// decodeSignature takes hashed Ed25519 ("ED") only. Library also takes old "Ed"
// and SLH-DSA, sloppy base64 and \r, so look first.
func decodeSignature(file []byte) (minisign.Signature, error) {
	bad := func(why string) (minisign.Signature, error) {
		return minisign.Signature{}, errors.New("signature file: " + why)
	}
	if len(file) > maxSignature {
		return bad("too big")
	}
	lines := strings.Split(string(bytes.TrimSuffix(file, []byte("\n"))), "\n")
	if len(lines) != 4 || bytes.IndexByte(file, '\r') >= 0 {
		return bad("not four lines")
	}
	if !strings.HasPrefix(lines[0], "untrusted comment: ") || !strings.HasPrefix(lines[2], "trusted comment: ") {
		return bad("no comments")
	}
	strict := base64.StdEncoding.Strict()
	sig, err := strict.DecodeString(lines[1])
	if err != nil || len(sig) != 2+8+64 || string(sig[:2]) != "ED" {
		return bad("not a hashed Ed25519 signature")
	}
	if global, err := strict.DecodeString(lines[3]); err != nil || len(global) != 64 {
		return bad("no signature of the comment")
	}
	return minisign.DecodeSignature(string(file))
}

// KeyTexts: both lists as they are built in, for the Rust part.
func KeyTexts() (release, bench string) { return releaseKeys, benchKeys }
