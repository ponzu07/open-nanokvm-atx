package middleware

import (
	"context"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"testing"

	"github.com/gin-gonic/gin"

	"NanoKVM-Server/config"
)

func TestLoginMark(t *testing.T) {
	original := loginMark
	authentication := config.GetInstance().Authentication
	forget := func() { login.marked, login.failed = false, false }
	t.Cleanup(func() {
		loginMark = original
		config.GetInstance().Authentication = authentication
		forget()
	})
	loginMark = filepath.Join(t.TempDir(), "login")

	token, err := GenerateJWT("admin")
	if err != nil {
		t.Fatal(err)
	}
	gin.SetMode(gin.TestMode)
	r := gin.New()
	r.GET("/", CheckToken(), func(c *gin.Context) { c.Status(http.StatusNoContent) })
	request := func(client, token string) {
		request := httptest.NewRequest(http.MethodGet, "/", nil)
		request.RemoteAddr = net.JoinHostPort(client, "1000")
		request.Header.Set("Authorization", "Bearer "+token)
		server := &net.TCPAddr{IP: net.ParseIP("192.0.2.1"), Port: 443}
		r.ServeHTTP(httptest.NewRecorder(), request.WithContext(context.WithValue(request.Context(), http.LocalAddrContextKey, server)))
	}
	expect := func(want, when string) {
		t.Helper()
		if content, _ := os.ReadFile(loginMark); string(content) != want {
			t.Fatalf("%s: %q, want %q", when, content, want)
		}
	}

	request("192.0.2.7", token)
	if _, err := os.Stat(loginMark); err == nil {
		t.Fatal("made the file, which only the guard may do")
	}

	for _, authentication := range []string{"enable", "disable"} {
		config.GetInstance().Authentication = authentication
		if err := os.WriteFile(loginMark, nil, 0o600); err != nil {
			t.Fatal(err)
		}
		request("127.0.0.1", token)
		request("::1", token)
		request("192.0.2.1", token)
		expect("", authentication+", requests of the unit itself")
		if authentication == "enable" {
			request("192.0.2.7", "wrong")
			expect("", "without a login")
		}
		request("192.0.2.7", token)
		expect("1", authentication+", with a login")
		forget()
	}
}
