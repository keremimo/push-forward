// Stand-in for minisign in sign_test.sh, where the real one is not installed. Only what the
// test and sign-release.sh use, and only keys without a password:
//
//	minisign -G -E -W -p PUB -s KEY
//	minisign -E -S -m FILE -x SIGNATURE     key: $MINISIGN_CONFIG_DIR/minisign.key
//	minisign -S -s KEY -m FILE -x SIGNATURE
package main

import (
	"bytes"
	"crypto/ed25519"
	"crypto/rand"
	"encoding/base64"
	"flag"
	"fmt"
	"log"
	"os"

	"github.com/jedisct1/go-minisign"
	"golang.org/x/crypto/blake2b"
)

func main() {
	log.SetFlags(0)
	gen, sign := flag.Bool("G", false, ""), flag.Bool("S", false, "")
	ed := flag.Bool("E", false, "")
	flag.Bool("W", false, "")
	pub, key := flag.String("p", "", ""), flag.String("s", "", "")
	file, out := flag.String("m", "", ""), flag.String("x", "", "")
	flag.Parse()
	switch {
	case *gen && *ed:
		makeKey(*pub, *key)
	case *sign && *ed && *key != "":
		log.Fatal("-E can only be used with -G, or with -S, -R and -C without -s") // as the real one
	case *sign && !*ed && *key == "":
		log.Fatal("stand-in: no SLH-DSA")
	case *sign:
		if *key == "" {
			*key = os.Getenv("MINISIGN_CONFIG_DIR") + "/minisign.key"
		}
		k, err := minisign.NewPrivateKeyFromFile(*key)
		check(err)
		s, err := k.SignFile(*file, minisign.SignOptions{Hashed: true})
		check(err)
		check(os.WriteFile(*out, s.Encode(), 0o644))
	default:
		log.Fatal("stand-in: not known")
	}
}

func makeKey(pub, key string) {
	p, s, err := ed25519.GenerateKey(rand.Reader)
	check(err)
	number := make([]byte, 8)
	rand.Read(number)
	sum := blake2b.Sum256(bytes.Join([][]byte{[]byte("Ed"), number, s}, nil))
	// kind, no password, kind of checksum, salt and limits of the password
	secret := bytes.Join([][]byte{[]byte("Ed\x00\x00B2"), make([]byte, 32+8+8), number, s, sum[:]}, nil)
	write := func(file string, b []byte) {
		check(os.WriteFile(file, []byte(fmt.Sprintf("untrusted comment: x\n%s\n", base64.StdEncoding.EncodeToString(b))), 0o600))
	}
	write(key, secret)
	write(pub, bytes.Join([][]byte{[]byte("Ed"), number, p}, nil))
}

func check(err error) {
	if err != nil {
		log.Fatal(err)
	}
}
