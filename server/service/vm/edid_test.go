package vm

import (
	"bytes"
	"mime/multipart"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/gin-gonic/gin"
)

// an EDID without content, but with a valid header and checksums
func testEdid() []byte {
	content := make([]byte, edidSize)
	copy(content, "\x00\xff\xff\xff\xff\xff\xff\x00\x06")
	return content
}

func useEdidFiles(t *testing.T) (*gin.Engine, string) {
	t.Helper()
	directory := t.TempDir()
	for file, name := range map[*string]string{
		&EdidDir: "presets", &CustomEdidDir: "own", &CustomEdidFlag: "own/edid_flag", &LT6911Edid: "chip",
	} {
		original := *file
		t.Cleanup(func() { *file = original })
		*file = filepath.Join(directory, name)
	}

	gin.SetMode(gin.TestMode)
	r := gin.New()
	service := &Service{}
	r.GET("/list", service.GetCustomEdidList)
	r.POST("/switch", service.SwitchEdid)
	r.POST("/delete", service.DeleteEdid)
	r.POST("/upload", service.UploadEdid)
	return r, directory
}

func answer(r *gin.Engine, request *http.Request) string {
	recorder := httptest.NewRecorder()
	r.ServeHTTP(recorder, request)
	return recorder.Body.String()
}

func post(r *gin.Engine, path, edid string) string {
	request := httptest.NewRequest("POST", path, strings.NewReader(`{"edid": "`+edid+`"}`))
	request.Header.Set("Content-Type", "application/json")
	return answer(r, request)
}

func uploadEdid(r *gin.Engine, name string, content []byte) string {
	var body bytes.Buffer
	form := multipart.NewWriter(&body)
	part, _ := form.CreateFormFile("file", name)
	_, _ = part.Write(content)
	_ = form.Close()
	request := httptest.NewRequest("POST", "/upload", &body)
	request.Header.Set("Content-Type", form.FormDataContentType())
	return answer(r, request)
}

func TestOwnEdidFiles(t *testing.T) {
	r, directory := useEdidFiles(t)
	const ok, list = `"code":0`, `"edidList":`

	if got := answer(r, httptest.NewRequest("GET", "/list", nil)); !strings.Contains(got, list+"[]") {
		t.Errorf("list without own files: %s", got)
	}

	for name, change := range map[string]func([]byte) []byte{
		"empty":    func([]byte) []byte { return nil },
		"short":    func(b []byte) []byte { return b[:128] },
		"long":     func(b []byte) []byte { return append(b, 0) },
		"header":   func(b []byte) []byte { b[0] = 1; b[127]--; return b },
		"checksum": func(b []byte) []byte { b[200]++; return b },
	} {
		if got := uploadEdid(r, "bad.bin", change(testEdid())); strings.Contains(got, ok) {
			t.Errorf("%s: taken", name)
		}
	}
	if got := uploadEdid(r, "wrong.txt", testEdid()); strings.Contains(got, ok) {
		t.Error("taken without .bin")
	}
	if got := uploadEdid(r, "own.bin", testEdid()); !strings.Contains(got, ok) {
		t.Fatalf("upload: %s", got)
	}
	if got := answer(r, httptest.NewRequest("GET", "/list", nil)); !strings.Contains(got, list+`["own.bin"]`) {
		t.Errorf("list: %s", got)
	}

	// The chip does not take it
	if err := os.Mkdir(LT6911Edid, 0o755); err != nil {
		t.Fatal(err)
	}
	if got := post(r, "/switch", "own.bin"); strings.Contains(got, ok) {
		t.Errorf("switched without the chip: %s", got)
	}
	if _, err := os.Stat(CustomEdidFlag); err == nil {
		t.Error("the page would show an EDID that is not in use")
	}
	if err := os.Remove(LT6911Edid); err != nil {
		t.Fatal(err)
	}
	if got := post(r, "/switch", "own.bin"); !strings.Contains(got, ok) {
		t.Errorf("switch: %s", got)
	}
	flag, _ := os.ReadFile(CustomEdidFlag)
	chip, _ := os.ReadFile(LT6911Edid)
	if string(flag) != "own.bin" || !bytes.Equal(chip, testEdid()) {
		t.Errorf("flag %q, chip %d bytes", flag, len(chip))
	}

	other := filepath.Join(directory, "other.bin")
	if err := os.WriteFile(other, nil, 0o644); err != nil {
		t.Fatal(err)
	}
	for _, name := range []string{"../other.bin", "edid_flag", ".."} {
		if got := post(r, "/delete", name); strings.Contains(got, ok) {
			t.Errorf("%s: deleted", name)
		}
	}
	if got := post(r, "/delete", "own.bin"); !strings.Contains(got, ok) {
		t.Errorf("delete: %s", got)
	}
}
