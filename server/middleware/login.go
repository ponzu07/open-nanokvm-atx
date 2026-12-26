package middleware

import (
	"errors"
	"net"
	"net/http"
	"os"
	"sync"

	"github.com/gin-gonic/gin"
	log "github.com/sirupsen/logrus"
)

// The guard (open-nanokvm-atx guard) makes this file at each start, empty. A byte in it tells that somebody
// has reached this release over the network. A new release without one gives way to the previous one after
// 15 minutes.
var loginMark = "/run/open-nanokvm-atx/login"

var login struct {
	sync.Mutex
	marked, failed bool
}

// markLogin notes the first request with a valid login, unless a program on the unit itself has sent it.
func markLogin(c *gin.Context) {
	login.Lock()
	defer login.Unlock()

	if login.marked || isFromUnit(c.Request) {
		return
	}

	file, err := os.OpenFile(loginMark, os.O_WRONLY, 0)
	if err == nil {
		_, err = file.Write([]byte("1"))
		err = errors.Join(err, file.Close())
	}
	if err != nil && !login.failed {
		log.Errorf("login not noted, trying again: %s", err)
	}
	login.marked, login.failed = err == nil, err != nil
}

func isFromUnit(r *http.Request) bool {
	host, _, _ := net.SplitHostPort(r.RemoteAddr)
	client := net.ParseIP(host)
	server, _ := r.Context().Value(http.LocalAddrContextKey).(*net.TCPAddr)

	return client.IsLoopback() || server != nil && client.Equal(server.IP)
}
