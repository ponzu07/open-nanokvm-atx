package assistant

import (
	"bytes"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"syscall"
	"testing"
	"time"

	"github.com/gin-gonic/gin"
)

// The test binary also plays the assistant, when it is called as "python".
func TestMain(m *testing.M) {
	if filepath.Base(os.Args[0]) == "python" {
		fakeAssistant()
		return
	}
	os.Exit(m.Run())
}

func fakeAssistant() {
	if os.Getenv("ASSISTANT_SOCKET") == "" {
		os.Exit(1)
	}
	for range 3000 { // more than a pipe holds
		fmt.Println("loading a library that likes to talk about itself")
	}
	if _, err := os.NewFile(3, "reports").Write(make([]byte, 8)); err != nil {
		os.Exit(1)
	}
	time.Sleep(300 * time.Millisecond)

	listener, err := net.Listen("unix", os.Getenv("ASSISTANT_SOCKET"))
	if err != nil {
		os.Exit(1)
	}
	_ = http.Serve(listener, http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_, _ = fmt.Fprintf(w, "%s %s", r.Method, r.URL)
		if r.URL.Path == "/last-page-closed" {
			_ = http.NewResponseController(w).Flush()
			os.Exit(0)
		}
	}))
}

func request(t *testing.T, server *httptest.Server, method, path string) (int, string) {
	t.Helper()
	req, _ := http.NewRequest(method, server.URL+path, nil)
	rsp, err := server.Client().Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = rsp.Body.Close() }()
	body, _ := io.ReadAll(rsp.Body)
	return rsp.StatusCode, string(body)
}

func TestAssistantRunsBehindTheServer(t *testing.T) {
	bin := t.TempDir()
	self, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(self, filepath.Join(bin, "python")); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", bin+":"+os.Getenv("PATH"))

	original := socketFile
	t.Cleanup(func() { socketFile = original })
	socketFile = filepath.Join(t.TempDir(), "assistant.sock")

	gin.SetMode(gin.TestMode)
	var panics bytes.Buffer
	r := gin.New()
	r.Use(gin.RecoveryWithWriter(&panics))
	service := NewService()
	r.POST("/start", service.Start)
	r.Any("/assistant/*path", service.Proxy)
	server := httptest.NewServer(r)
	defer server.Close()

	if code, body := request(t, server, "GET", "/assistant/"); code != http.StatusBadGateway || !strings.Contains(body, "not running") {
		t.Fatalf("before the start: %d %s", code, body)
	}
	if _, body := request(t, server, "POST", "/start"); !strings.Contains(body, `"code":-2`) {
		t.Fatalf("a program that fails: %s", body)
	}

	t.Setenv("ASSISTANT_SOCKET", socketFile)
	for _, status := range []string{"starting", "running"} {
		if _, body := request(t, server, "POST", "/start"); !strings.Contains(body, `"code":0,"status":"`+status) {
			t.Fatalf("want %s, got %s", status, body)
		}
		// ready at once: nobody has to wait or reload
		if code, body := request(t, server, "POST", "/assistant/socket.io/?EIO=4"); code != http.StatusOK || body != "POST /socket.io/?EIO=4" {
			t.Fatalf("request to the assistant: %d %s", code, body)
		}
	}

	if _, body := request(t, server, "GET", "/assistant/last-page-closed"); body != "GET /last-page-closed" {
		t.Fatalf("last answer: %s", body)
	}
	if panics.Len() > 0 {
		t.Fatalf("panic: %s", panics.String())
	}
}

func TestPassReportsLetsGoAtTheEnd(t *testing.T) {
	sockets, err := syscall.Socketpair(syscall.AF_UNIX, syscall.SOCK_SEQPACKET, 0)
	if err != nil {
		t.Fatal(err)
	}
	sent := [][]byte{
		{0, 1, 2, 3, 4, 0},       // absolute position
		{0, 0, 4, 0, 0, 0, 0, 0}, // a key
		make([]byte, 8),
		{1, 0, 0, 0}, // the start of a drag
	}
	for _, report := range sent {
		if _, err := syscall.Write(sockets[1], report); err != nil {
			t.Fatal(err)
		}
	}
	_ = syscall.Close(sockets[1])

	var written [][]byte
	passReports(os.NewFile(uintptr(sockets[0]), "reports"), func(report []byte) {
		if report != nil {
			written = append(written, report)
		}
	})
	if want := append(sent, make([]byte, 4)); !reflect.DeepEqual(written, want) {
		t.Fatalf("written: %v", written)
	}
}
