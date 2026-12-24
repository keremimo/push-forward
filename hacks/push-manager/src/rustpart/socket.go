package rustpart

import (
	"net"
	"net/http"
	"time"
)

// Socket gives a WebSocket request to the part, with the browser's connection itself: ReverseProxy
// would copy each byte twice more. The part checks who asks, and answers. Origin and token too.
func (p *Part) Socket(w http.ResponseWriter, r *http.Request) {
	run := p.running(r.Context(), false)
	if run == nil {
		away(w)
		return
	}
	key := r.Header.Get("Sec-WebSocket-Key")
	if r.Method != http.MethodGet || key == "" || r.Header.Get("Sec-WebSocket-Version") != "13" {
		http.Error(w, "WebSocket required", http.StatusBadRequest)
		return
	}
	conn, more, err := http.NewResponseController(w).Hijack()
	if err != nil {
		http.Error(w, "WebSocket required", http.StatusBadRequest)
		return
	}
	defer conn.Close() // the part has its own
	tcp, ok := conn.(*net.TCPConn)
	if !ok || more.Reader.Buffered() > 0 { // a browser waits for the answer first
		return
	}
	_ = tcp.SetDeadline(time.Time{})
	file, err := tcp.File()
	if err != nil {
		return
	}
	defer file.Close()
	asks := map[string]string{"host": r.Host, "origin": r.Header.Get("Origin"), "key": key, "token": r.URL.Query().Get("token")}
	if err := run.send(map[string]any{"socket": asks}, file); err != nil {
		p.c.Logf("parts: a WebSocket was not given on: %v", err)
	}
}
