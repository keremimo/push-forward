// Package brand has the product's name and addresses. The Makefile sets them
// from brand.env in the repo root; the values here are for a plain `go build`.
package brand

var (
	Name = "dev"
	Slug = "dev"

	Repo       string // OWNER/REPO at GitHub, empty: none
	UpdateURL  string // empty: never ask for updates
	CatalogURL string
	HomeURL    string
	HelpURL    string
	BridgeURL  string // of our yabridge, for the part in Rust. Empty: this build has none
)
