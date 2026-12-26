package kvmadmin

import (
	"encoding/json"
	"net/http/httptest"
	"os"
	"path/filepath"
	"testing"

	"github.com/gin-gonic/gin"
)

func state(t *testing.T) string {
	t.Helper()
	recorder := httptest.NewRecorder()
	c, _ := gin.CreateTestContext(recorder)
	NewService().GetStatus(c)
	var answer struct{ Data struct{ State string } }
	if err := json.Unmarshal(recorder.Body.Bytes(), &answer); err != nil {
		t.Fatal(err)
	}
	return answer.Data.State
}

func TestUninstallStopsTheServiceAndDeletesItsData(t *testing.T) {
	original := ConfigDir
	t.Cleanup(func() { ConfigDir = original })
	directory := t.TempDir()
	ConfigDir = filepath.Join(directory, "kvmadmin")
	calls := filepath.Join(directory, "calls")
	systemctl := func(result string) {
		script := "#!/bin/sh\necho \"$*\" >>" + calls + "\nexit " + result + "\n"
		if err := os.WriteFile(filepath.Join(directory, "systemctl"), []byte(script), 0o700); err != nil {
			t.Fatal(err)
		}
	}
	t.Setenv("PATH", directory+":"+os.Getenv("PATH"))

	if got := state(t); got != "notInstall" {
		t.Fatalf("without data: %s", got)
	}
	if err := os.MkdirAll(filepath.Join(ConfigDir, "data"), 0o700); err != nil {
		t.Fatal(err)
	}
	if got := state(t); got != "notRunning" {
		t.Fatalf("with data: %s", got)
	}

	systemctl("1")
	if err := uninstall(); err == nil {
		t.Fatal("deleted the data of a program that still runs")
	}
	if got := state(t); got != "notRunning" {
		t.Fatalf("after a failed uninstall: %s", got)
	}

	systemctl("0")
	for range 2 { // the second time there is nothing to do
		if err := uninstall(); err != nil {
			t.Fatal(err)
		}
	}
	if got := state(t); got != "notInstall" {
		t.Fatalf("after uninstall: %s", got)
	}
	if got, _ := os.ReadFile(calls); string(got) != "stop kvmadmin.service\nstop kvmadmin.service\ndisable kvmadmin.service\n" {
		t.Fatalf("calls of systemctl: %q", got)
	}
}
