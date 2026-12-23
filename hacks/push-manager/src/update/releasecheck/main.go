// Command releasecheck is for scripts/sign-release.sh, on the owner's computer: do the files of
// a release fit together, and would a Push with this version take it? Same code and same
// built-in keys as push-manager. The Makefile builds both with the same flags.
//
//	release-check DIST NUMBER             archive and manifest in DIST, keys in the program
//	release-check DIST NUMBER SIGNATURE   and is this signature by one of the keys?
//
// NUMBER is the one that package-release.sh prints. Everything is read from the archive, not
// from files beside it. Prints the numbers of the keys, or the number of the one that signed.
package main

import (
	"archive/tar"
	"bytes"
	"compress/gzip"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"os"
	"path/filepath"
	"sort"
	"strings"

	"github.com/jedisct1/go-minisign"

	"push-manager/update"
)

var buildVersion string // Makefile

func main() {
	log.SetFlags(0)
	log.SetPrefix("release-check: ")
	if len(os.Args) != 3 && len(os.Args) != 4 {
		log.Fatal("usage: release-check DIST NUMBER [SIGNATURE]")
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
	manifest := read(filepath.Join(os.Args[1], "manifest.json"))
	program, err := checkFiles(os.Args[1], manifest, os.Args[2])
	if err != nil {
		log.Fatal(err)
	}
	for _, k := range keys {
		if !bytes.Contains(program, []byte(text(k))) {
			log.Fatalf("key %s is not in the push-manager of the archive", update.KeyNumber(k))
		}
	}
	if len(os.Args) == 3 {
		for _, k := range keys {
			fmt.Println(update.KeyNumber(k))
		}
		return
	}

	sig := read(os.Args[3])
	number, err := update.Verify(manifest, [][]byte{sig}, keys)
	if err != nil {
		log.Fatal(why(sig, keys))
	}
	fmt.Println(number)
}

// checkFiles: is manifest of this version, for the archive in dist, and are the files in there
// the ones with this number? Returns push-manager out of the archive.
func checkFiles(dist string, manifest []byte, number string) ([]byte, error) {
	var m update.Manifest
	if err := json.Unmarshal(manifest, &m); err != nil {
		return nil, fmt.Errorf("manifest.json: %w", err)
	}
	if m.Version != buildVersion {
		return nil, fmt.Errorf("manifest.json is for version %q, not %s", m.Version, buildVersion)
	}
	if m.Layout < 1 {
		return nil, update.ErrNoLayout
	}
	if m.Tarball.Name == "" || filepath.Base(m.Tarball.Name) != m.Tarball.Name {
		return nil, fmt.Errorf("bad name of the archive: %q", m.Tarball.Name)
	}
	archive := read(filepath.Join(dist, m.Tarball.Name))
	if hash(archive) != m.Tarball.SHA256 || int64(len(archive)) != m.Tarball.Size {
		return nil, errors.New("the archive is not the one in manifest.json")
	}
	files, err := unpack(archive)
	if err != nil {
		return nil, fmt.Errorf("archive: %w", err)
	}
	delete(files, "manifest.json") // cannot be in its own list
	var lines []string
	for name, b := range files {
		lines = append(lines, hash(b)+"  "+name+"\n")
	}
	sort.Strings(lines) // as package-release.sh
	if got := hash([]byte(strings.Join(lines, ""))); got != number {
		return nil, fmt.Errorf("the files in the archive have the number %s, not %s", got, number)
	}
	if len(m.Files) != len(files) {
		return nil, errors.New("manifest.json lists other files than the archive has")
	}
	for _, f := range m.Files {
		if b, ok := files[f.Path]; !ok || hash(b) != f.SHA256 || int64(len(b)) != f.Size {
			return nil, fmt.Errorf("%s in the archive is not the one in manifest.json", f.Path)
		}
	}
	return files["push-manager/push-manager"], nil
}

// unpack returns the files by their path below the one top folder.
func unpack(archive []byte) (map[string][]byte, error) {
	z, err := gzip.NewReader(bytes.NewReader(archive))
	if err != nil {
		return nil, err
	}
	files := map[string][]byte{}
	for r := tar.NewReader(z); ; {
		h, err := r.Next()
		if err == io.EOF {
			return files, nil
		}
		if err != nil {
			return nil, err
		}
		if h.Typeflag == tar.TypeDir {
			continue
		}
		_, name, _ := strings.Cut(h.Name, "/")
		if _, twice := files[name]; twice || name == "" || h.Typeflag != tar.TypeReg {
			return nil, fmt.Errorf("%q does not belong there", h.Name)
		}
		if files[name], err = io.ReadAll(r); err != nil {
			return nil, err
		}
	}
}

func hash(b []byte) string { return fmt.Sprintf("%x", sha256.Sum256(b)) }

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
