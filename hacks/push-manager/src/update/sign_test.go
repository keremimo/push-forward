package update

import (
	"bytes"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"

	minisign "github.com/jedisct1/go-minisign"
)

const signDir = "testdata/sign"

func fixtureFile(t testing.TB, name string) []byte {
	t.Helper()
	b, err := os.ReadFile(filepath.Join(signDir, name))
	if err != nil {
		t.Fatal(err)
	}
	return b
}

// testKeys: throwaway keys by name (release, spare, slhdsa).
func testKeys(t testing.TB, names ...string) []PublicKey {
	t.Helper()
	var keys []PublicKey
	for _, n := range names {
		k, err := minisign.DecodePublicKey(string(fixtureFile(t, "test-only-"+n+".pub")))
		if err != nil {
			t.Fatal(err)
		}
		keys = append(keys, k)
	}
	return keys
}

func testSign(t testing.TB, key string, body []byte) []byte {
	t.Helper()
	sk, err := minisign.DecodePrivateKey(string(fixtureFile(t, "test-only-"+key+".key")))
	if err != nil {
		t.Fatal(err)
	}
	s, err := sk.Sign(body, minisign.SignOptions{Hashed: true})
	if err != nil {
		t.Fatal(err)
	}
	return s.Encode()
}

// cases.txt: files made with the real minisign. The Rust updater gets the same.
func TestVerifyCases(t *testing.T) {
	n := 0
	for _, line := range strings.Split(string(fixtureFile(t, "cases.txt")), "\n") {
		if line == "" || line[0] == '#' {
			continue
		}
		f := strings.Split(line, "|")
		if len(f) != 5 {
			t.Fatalf("bad line %q", line)
		}
		n++
		t.Run(strings.TrimSpace(f[0]), func(t *testing.T) {
			var sigs [][]byte
			for _, s := range strings.Fields(f[2]) {
				sigs = append(sigs, fixtureFile(t, s))
			}
			got, err := Verify(fixtureFile(t, strings.TrimSpace(f[1])), sigs, testKeys(t, strings.Fields(f[3])...))
			if want := strings.TrimSpace(f[4]); want != "refused" {
				if number := KeyNumber(testKeys(t, want)[0]); err != nil || got != number {
					t.Fatalf("got %q %v, want %s", got, err, number)
				}
			} else if !errors.Is(err, ErrNotSigned) || got != "" {
				t.Fatalf("got %q %v, want ErrNotSigned", got, err)
			}
		})
	}
	if n < 19 {
		t.Fatalf("only %d cases", n)
	}
}

// Every byte counts, but for the first line: that comment is not signed.
func TestVerifyEveryByte(t *testing.T) {
	man, sig, keys := fixtureFile(t, "manifest.json"), fixtureFile(t, "release.minisig"), testKeys(t, "release", "spare")
	for i := range man {
		b := bytes.Clone(man)
		b[i] ^= 1
		if _, err := Verify(b, [][]byte{sig}, keys); err == nil {
			t.Fatalf("manifest byte %d changed: accepted", i)
		}
	}
	for i := bytes.IndexByte(sig, '\n'); i < len(sig); i++ {
		for _, x := range []byte{1, 2, 4, 32} {
			b := bytes.Clone(sig)
			b[i] ^= x
			if _, err := Verify(man, [][]byte{b}, keys); err == nil {
				t.Fatalf("signature file byte %d ^ %d: accepted", i, x)
			}
		}
		if _, err := Verify(man, [][]byte{sig[:i]}, keys); err == nil && i < len(sig)-1 {
			t.Fatalf("signature file cut at %d: accepted", i)
		}
	}
}

func TestVerifyOddFiles(t *testing.T) {
	man, sig, keys := fixtureFile(t, "manifest.json"), fixtureFile(t, "release.minisig"), testKeys(t, "release")
	for name, b := range map[string][]byte{
		"10 MB":                     append(bytes.Clone(sig), bytes.Repeat([]byte("\n"), 10<<20)...),
		"10 MB comment":             append([]byte("untrusted comment: "+strings.Repeat("x", 10<<20)), sig[bytes.IndexByte(sig, '\n'):]...),
		"more behind it":            append(bytes.Clone(sig), "x\n"...),
		"two in one":                append(bytes.Clone(sig), sig...),
		"carriage return, comment":  bytes.Replace(sig, []byte("manifest.json\n"), []byte("manifest.json\r\n"), 1),
		"no first line":             sig[bytes.IndexByte(sig, '\n')+1:],
		"not base64":                []byte("untrusted comment: x\n%%%\ntrusted comment: x\n%%%\n"),
		"nothing but line ends":     []byte("\n\n\n\n"),
		"trusted comment not named": bytes.Replace(sig, []byte("\ntrusted comment: "), []byte("\nTrusted comment: "), 1),
	} {
		if _, err := Verify(man, [][]byte{b}, keys); !errors.Is(err, ErrNotSigned) {
			t.Errorf("%s: %v", name, err)
		}
	}
	// SLH-DSA is refused also when its key is in the list
	if _, err := Verify(man, [][]byte{fixtureFile(t, "slhdsa.minisig2")}, testKeys(t, "slhdsa")); !errors.Is(err, ErrNotSigned) {
		t.Errorf("SLH-DSA with its key: %v", err)
	}
	// Old format is refused with a key of its own kind
	if _, err := Verify(man, [][]byte{fixtureFile(t, "legacy.minisig")}, keys); !errors.Is(err, ErrNotSigned) {
		t.Errorf("old format: %v", err)
	}
	if _, err := Verify(man, [][]byte{sig}, []PublicKey{{}}); !errors.Is(err, ErrNotSigned) {
		t.Errorf("empty key: %v", err)
	}
}

func pubLine(t testing.TB, file string) string {
	t.Helper()
	b, err := os.ReadFile(file)
	if err != nil {
		t.Fatal(err)
	}
	lines := strings.Split(string(b), "\n")
	if len(lines) < 2 {
		t.Fatalf("%s has no key", file)
	}
	return lines[1]
}

func TestParseKeys(t *testing.T) {
	rel, spare := pubLine(t, signDir+"/test-only-release.pub"), pubLine(t, signDir+"/test-only-spare.pub")
	if keys, err := ParseKeys(rel + " " + spare); err != nil || len(keys) != 2 || KeyNumber(keys[0]) != "B633F52318D5418D" {
		t.Fatalf("%v %v", keys, err)
	}
	if keys, err := ParseKeys(""); err != nil || len(keys) != 0 {
		t.Fatalf("empty: %v %v", keys, err)
	}
	// One bad key: none at all
	for _, bad := range []string{"x", rel + " x", rel[:55] + " " + spare, rel + " " + pubLine(t, signDir+"/test-only-slhdsa.pub")} {
		if keys, err := ParseKeys(bad); err == nil || keys != nil {
			t.Errorf("%q: %v %v", bad, keys, err)
		}
	}
}

func setKeys(t *testing.T, release, bench string) {
	r, b := releaseKeys, benchKeys
	t.Cleanup(func() { releaseKeys, benchKeys = r, b })
	releaseKeys, benchKeys = release, bench
}

// The private halves of the test keys are in the repo: anybody can sign with them.
func TestTestKeysOnlyInBenchBuilds(t *testing.T) {
	rel, slh := pubLine(t, signDir+"/test-only-release.pub"), pubLine(t, signDir+"/test-only-slhdsa.pub")
	other := "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3" // minisign's own
	for _, v := range []string{"1.0.0", "1.0.0-beta.1", "0.2.1-alpha", "dev", "", "1.0.0-bench.1", "1.0.0-benchmark"} {
		setKeys(t, "", rel)
		if keys, _ := BuiltInKeys(v); keys != nil {
			t.Errorf("%q takes the bench keys", v)
		}
		for _, name := range []string{"release", "spare"} {
			setKeys(t, other+" "+pubLine(t, signDir+"/test-only-"+name+".pub"), "")
			if keys, err := BuiltInKeys(v); keys != nil || err == nil {
				t.Errorf("%q takes test key %s: %v", v, name, err)
			}
		}
		setKeys(t, slh, "")
		if keys, err := BuiltInKeys(v); keys != nil || err == nil {
			t.Errorf("%q takes the SLH-DSA key", v)
		}
		setKeys(t, other, rel)
		if keys, err := BuiltInKeys(v); err != nil || len(keys) != 1 || KeyNumber(keys[0]) != "E7620F1842B4E81F" {
			t.Errorf("%q: %v %v", v, keys, err)
		}
	}
	setKeys(t, other, rel)
	if keys, err := BuiltInKeys("0.2.1-bench"); err != nil || len(keys) != 1 || KeyNumber(keys[0]) != "B633F52318D5418D" {
		t.Errorf("bench build: %v %v", keys, err)
	}
}

// keys/*.pub go into every release.
func TestRepoKeys(t *testing.T) {
	const root = "../../../../"
	if _, err := os.Stat(root + "keys/README.md"); err != nil {
		t.Fatal("keys folder not found: ", err)
	}
	test, _ := filepath.Glob(signDir + "/test-only-*.pub")
	if len(test) != 3 {
		t.Fatalf("test keys: %v", test)
	}
	files, _ := filepath.Glob(root + "keys/*")
	for _, f := range files {
		if filepath.Base(f) == "README.md" {
			continue
		}
		if filepath.Ext(f) != ".pub" {
			t.Errorf("%s: only public keys belong here", f)
			continue
		}
		line := pubLine(t, f)
		for _, k := range test {
			if line == pubLine(t, k) {
				t.Errorf("%s is the test key %s", f, k)
			}
		}
		setKeys(t, line, "")
		if keys, err := BuiltInKeys("1.0.0"); err != nil || len(keys) != 1 {
			t.Errorf("%s: %v", f, err)
		}
	}
}
