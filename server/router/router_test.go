package router

import (
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/gin-gonic/gin"
)

func TestBrowsersFetchTheIndexEveryTime(t *testing.T) {
	executable, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	directory := filepath.Join(filepath.Dir(executable), "web")
	if err := os.Mkdir(directory, 0o755); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = os.RemoveAll(directory) })
	for _, name := range []string{"index.html", "script.js"} {
		if err := os.WriteFile(filepath.Join(directory, name), []byte(name), 0o644); err != nil {
			t.Fatal(err)
		}
	}

	gin.SetMode(gin.TestMode)
	r := gin.New()
	web(r)

	for _, test := range []struct {
		path, cacheControl string
		want               int
	}{
		{"/", "no-store", http.StatusOK},
		{"/script.js", "", http.StatusNotModified},
	} {
		request := httptest.NewRequest(http.MethodGet, test.path, nil)
		request.Header.Set("If-Modified-Since", time.Now().Add(time.Hour).UTC().Format(http.TimeFormat))
		recorder := httptest.NewRecorder()
		r.ServeHTTP(recorder, request)
		if got := recorder.Header().Get("Cache-Control"); recorder.Code != test.want || got != test.cacheControl {
			t.Errorf("%s: %d %q", test.path, recorder.Code, got)
		}
	}
}
