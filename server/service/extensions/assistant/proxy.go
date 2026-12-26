package assistant

import (
	"context"
	"net"
	"net/http"
	"net/http/httputil"
	"net/url"

	"github.com/gin-gonic/gin"
	log "github.com/sirupsen/logrus"
)

// The assistant listens only here. Its page is part of this server's, with the same login and HTTPS.
var socketFile = "/run/kvm/assistant.sock"

var proxy = http.StripPrefix("/assistant", &httputil.ReverseProxy{
	Rewrite: func(r *httputil.ProxyRequest) {
		r.SetURL(&url.URL{Scheme: "http", Host: "assistant"})
	},
	Transport: &http.Transport{
		DialContext: func(ctx context.Context, _, _ string) (net.Conn, error) {
			return new(net.Dialer).DialContext(ctx, "unix", socketFile)
		},
	},
	ErrorHandler: func(w http.ResponseWriter, _ *http.Request, err error) {
		log.Debugf("assistant: %s", err)
		http.Error(w, "The assistant is not running. Start it from the menu again.", http.StatusBadGateway)
	},
})

func (s *Service) Proxy(ctx *gin.Context) {
	defer func() {
		// The assistant ends with its page, often in the middle of the live picture
		if err := recover(); err != nil && err != http.ErrAbortHandler {
			panic(err)
		}
	}()

	proxy.ServeHTTP(ctx.Writer, ctx.Request)
}
