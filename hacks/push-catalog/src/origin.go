// origin.go -- same gate as Push Manager's origin.go: a page of another web
// site cannot change anything. Other port = other site, also on same Push.
// Push Manager, hacks and curl send no Origin and no Sec-Fetch-Site: they pass.
package main

import "net/http"

// refuseCrossSite answers 403 before the handler runs. Every method but GET,
// HEAD and OPTIONS is checked, so a route that acts must refuse those three.
func refuseCrossSite(next http.Handler) http.Handler {
	var p http.CrossOriginProtection
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if p.Check(r) != nil {
			http.Error(w, "This request comes from another web site.", http.StatusForbidden)
			return
		}
		next.ServeHTTP(w, r)
	})
}
