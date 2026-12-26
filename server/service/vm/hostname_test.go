package vm

import (
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/gin-gonic/gin"
)

func TestValidHostname(t *testing.T) {
	for name, want := range map[string]bool{
		"kvm-1a2b":     true,
		"KVM.home.lan": true,
		"7":            true,
		"":             false,
		"my kvm":       false,
		"-kvm":         false,
		"kvm-":         false,
		"kvm.":         false,
		"kvm..lan":     false,
		"a;b":          false,
		"kvm\nroot":    false,
	} {
		if got := validHostname.MatchString(name); got != want {
			t.Errorf("%q: %t, want %t", name, got, want)
		}
	}
}

func TestSetHostnameRefusesALongName(t *testing.T) {
	gin.SetMode(gin.TestMode)
	recorder := httptest.NewRecorder()
	c, _ := gin.CreateTestContext(recorder)
	c.Request = httptest.NewRequest("POST", "/", strings.NewReader(`{"hostname": "`+strings.Repeat("a", 65)+`"}`))
	c.Request.Header.Set("Content-Type", "application/json")
	(&Service{}).SetHostname(c)
	if body := recorder.Body.String(); !strings.Contains(body, `"code":-1`) {
		t.Fatal(body)
	}
}
