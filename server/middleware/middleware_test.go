package middleware

import (
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/gin-gonic/gin"
)

func TestRequestsOfTheUnitItselfNeedALogin(t *testing.T) {
	gin.SetMode(gin.TestMode)
	r := gin.New()
	r.GET("/", CheckToken(), func(c *gin.Context) { c.Status(http.StatusNoContent) })
	token, err := GenerateJWT("admin")
	if err != nil {
		t.Fatal(err)
	}

	for _, test := range []struct {
		address, token string
		want           int
	}{
		{"127.0.0.1:1000", "", http.StatusUnauthorized},
		{"[::1]:1000", "", http.StatusUnauthorized},
		{"192.0.2.1:1000", "", http.StatusUnauthorized},
		{"127.0.0.1:1000", "wrong", http.StatusUnauthorized},
		{"127.0.0.1:1000", token, http.StatusNoContent},
	} {
		request := httptest.NewRequest(http.MethodGet, "/", nil)
		request.RemoteAddr = test.address
		request.AddCookie(&http.Cookie{Name: "nano-kvm-token", Value: test.token})
		recorder := httptest.NewRecorder()
		r.ServeHTTP(recorder, request)
		if recorder.Code != test.want {
			t.Errorf("%s: %d, want %d", test.address, recorder.Code, test.want)
		}
	}
}

func TestSameOrigin(t *testing.T) {
	gin.SetMode(gin.TestMode)
	r := gin.New()
	r.Use(SameOrigin())
	r.GET("/", func(c *gin.Context) { c.Status(http.StatusNoContent) })

	for _, test := range []struct {
		host, origin string
		want         int
	}{
		{"kvm.example", "", http.StatusNoContent}, // not a browser
		{"kvm.example", "https://kvm.example", http.StatusNoContent},
		{"kvm.example:8443", "https://kvm.example:8443", http.StatusNoContent},
		{"kvm.example", "https://kvm.example:8999", http.StatusNoContent}, // NanoKVM Admin
		{"[fd00::1]", "https://[fd00::1]", http.StatusNoContent},
		{"kvm.example", "https://evil.example", http.StatusForbidden},
		{"kvm.example", "https://kvm.example.evil.example", http.StatusForbidden},
		{"kvm.example", "null", http.StatusForbidden},
		{"kvm.example", "%", http.StatusForbidden},
	} {
		request := httptest.NewRequest(http.MethodGet, "/", nil)
		request.Host = test.host
		if test.origin != "" {
			request.Header.Set("Origin", test.origin)
		}
		recorder := httptest.NewRecorder()
		r.ServeHTTP(recorder, request)
		if recorder.Code != test.want {
			t.Errorf("%s from %q: %d, want %d", test.host, test.origin, recorder.Code, test.want)
		}
	}
}
