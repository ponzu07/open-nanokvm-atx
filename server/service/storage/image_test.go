package storage

import (
	"bytes"
	"mime/multipart"
	"net/http/httptest"
	"os"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/gin-gonic/gin"
)

func useImageDirectory(t *testing.T) string {
	t.Helper()
	original := imageDirectory
	t.Cleanup(func() { imageDirectory = original })
	imageDirectory = filepath.Join(t.TempDir(), "data")
	if err := os.Mkdir(imageDirectory, 0o755); err != nil {
		t.Fatal(err)
	}
	gin.SetMode(gin.TestMode)
	return imageDirectory
}

func upload(t *testing.T, name string, chunks ...string) {
	t.Helper()
	for i, chunk := range chunks {
		var body bytes.Buffer
		form := multipart.NewWriter(&body)
		_ = form.WriteField("chunkIndex", strconv.Itoa(i))
		_ = form.WriteField("chunkSize", strconv.Itoa(len(chunks[0])))
		_ = form.WriteField("totalChunks", strconv.Itoa(len(chunks)))
		part, _ := form.CreateFormFile("file", name)
		_, _ = part.Write([]byte(chunk))
		_ = form.Close()

		recorder := httptest.NewRecorder()
		c, _ := gin.CreateTestContext(recorder)
		c.Request = httptest.NewRequest("POST", "/", &body)
		c.Request.Header.Set("Content-Type", form.FormDataContentType())
		(&Service{}).UploadImage(c) // NewService would remove the part of the image that is there so far
		if !strings.Contains(recorder.Body.String(), "chunk_uploaded") {
			t.Fatalf("chunk %d: %s", i, recorder.Body)
		}
	}
}

func TestUploadReplacesALongerImage(t *testing.T) {
	directory := useImageDirectory(t)

	for _, chunks := range [][]string{{"four", "+two"}, {"new"}} {
		upload(t, "disk.iso", chunks...)
		data, err := os.ReadFile(filepath.Join(directory, "disk.iso"))
		if err != nil {
			t.Fatal(err)
		}
		if want := strings.Join(chunks, ""); string(data) != want {
			t.Fatalf("%q, want %q", data, want)
		}
	}
}

func TestUploadFreesPartsOfOldImages(t *testing.T) {
	useImageDirectory(t)
	stopped, arriving := partPath("stopped.iso"), partPath("arriving.iso")
	for path, age := range map[string]time.Duration{stopped: 2 * time.Hour, arriving: time.Minute} {
		if err := os.WriteFile(path, nil, 0o644); err != nil {
			t.Fatal(err)
		}
		changed := time.Now().Add(-age)
		if err := os.Chtimes(path, changed, changed); err != nil {
			t.Fatal(err)
		}
	}

	upload(t, "disk.iso", "new")
	if parts, _ := filepath.Glob(partPath("*")); !slices.Equal(parts, []string{arriving}) {
		t.Fatalf("%q, want only %q", parts, arriving)
	}
}

func TestDeleteOnlyImages(t *testing.T) {
	directory := useImageDirectory(t)
	parent := filepath.Dir(directory)

	for _, test := range []struct {
		path, request string
		deleted       bool
	}{
		{directory + "/disk.ISO", directory + "/disk.ISO", true},
		{directory + "/notes.txt", directory + "/notes.txt", false},
		{parent + "/other.iso", directory + "/../other.iso", false},
		{parent + "/data-other.iso", parent + "/data-other.iso", false},
	} {
		if err := os.WriteFile(test.path, nil, 0o644); err != nil {
			t.Fatal(err)
		}
		c, _ := gin.CreateTestContext(httptest.NewRecorder())
		c.Request = httptest.NewRequest("POST", "/", strings.NewReader(`{"file": "`+test.request+`"}`))
		c.Request.Header.Set("Content-Type", "application/json")
		NewService().DeleteImage(c)
		if _, err := os.Stat(test.path); os.IsNotExist(err) != test.deleted {
			t.Errorf("%s: deleted %t, want %t", test.request, os.IsNotExist(err), test.deleted)
		}
	}
}
