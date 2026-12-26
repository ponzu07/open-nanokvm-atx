package auth

import (
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/gin-gonic/gin"
)

func login(address string, body string) (string, time.Duration) {
	recorder := httptest.NewRecorder()
	c, _ := gin.CreateTestContext(recorder)
	c.Request = httptest.NewRequest(http.MethodPost, "/api/auth/login", strings.NewReader(body))
	c.Request.Header.Set("Content-Type", "application/json")
	c.Request.RemoteAddr = address

	start := time.Now()
	NewService().Login(c)
	return recorder.Body.String(), time.Since(start)
}

func TestWrongPasswordsOfOneAddressWaitForEachOther(t *testing.T) {
	gin.SetMode(gin.TestMode)
	wrong := make(chan time.Duration, 2)
	start := time.Now()
	for range 2 {
		go func() {
			login("192.0.2.1:1000", `{"username":"nobody","password":"wrong"}`)
			wrong <- time.Since(start)
		}()
	}
	time.Sleep(200 * time.Millisecond)

	other := make(chan time.Duration, 1)
	go func() {
		login("192.0.2.2:1000", `{"username":"nobody","password":"wrong"}`)
		other <- time.Since(start)
	}()

	first, second, neighbour := <-wrong, <-wrong, <-other
	if first < 2*time.Second || second < 4*time.Second {
		t.Fatalf("answers after %s and %s", first, second)
	}
	if neighbour > 3500*time.Millisecond {
		t.Fatalf("another address waited %s", neighbour)
	}
}
