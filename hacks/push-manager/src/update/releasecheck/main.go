// Command releasecheck is for scripts/sign-release.sh, on the owner's computer: would a Push
// with this build take the release? Same code and same built-in keys as push-manager, and
// nothing else. The Makefile builds both with the same flags.
//
//	release-check PROGRAM                      are good keys in the push-manager PROGRAM?
//	release-check PROGRAM MANIFEST SIGNATURE   and is this signature by one of them?
//
// Prints the numbers of the keys, or the number of the one that signed.
package main

import (
	"bytes"
	"encoding/base64"
	"fmt"
	"log"
	"os"

	"github.com/jedisct1/go-minisign"

	"push-manager/update"
)

var buildVersion string // Makefile

func main() {
	log.SetFlags(0)
	log.SetPrefix("release-check: ")
	if len(os.Args) != 2 && len(os.Args) != 4 {
		log.Fatal("usage: release-check PROGRAM [MANIFEST SIGNATURE]")
	}
	if buildVersion == "" || update.Bench(buildVersion) {
		log.Fatalf("version %q is not for a release", buildVersion)
	}
	keys, err := update.BuiltInKeys(buildVersion)
	if err != nil {
		log.Fatal(err)
	}
	if len(keys) == 0 {
		log.Fatal("this version has no keys built in, so it can never update (keys/README.md)")
	}
	program := read(os.Args[1])
	for _, k := range keys {
		if !bytes.Contains(program, []byte(text(k))) {
			log.Fatalf("key %s is not in %s", update.KeyNumber(k), os.Args[1])
		}
	}
	if len(os.Args) == 2 {
		for _, k := range keys {
			fmt.Println(update.KeyNumber(k))
		}
		return
	}

	sig := read(os.Args[3])
	number, err := update.Verify(read(os.Args[2]), [][]byte{sig}, keys)
	if err != nil {
		log.Fatal(why(sig, keys))
	}
	fmt.Println(number)
}

// why: words for the owner. The answer is no already.
func why(file []byte, keys []update.PublicKey) string {
	sig, err := minisign.DecodeSignature(string(file))
	if err != nil {
		return "not a signature: " + err.Error()
	}
	number := update.KeyNumber(update.PublicKey{KeyId: sig.KeyId})
	for _, k := range keys {
		if k.KeyId == sig.KeyId {
			return "the signature by key " + number + " is not good"
		}
	}
	return "key " + number + " is not built into this version, so no Push would take the release"
}

// text is the key as in keys/*.pub and in the program.
func text(k update.PublicKey) string {
	return base64.StdEncoding.EncodeToString(append(append(k.SignatureAlgorithm[:], k.KeyId[:]...), k.PublicKey[:]...))
}

func read(file string) []byte {
	b, err := os.ReadFile(file)
	if err != nil {
		log.Fatal(err)
	}
	return b
}
