package vm

import (
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"NanoKVM-Server/service/auth"

	"github.com/gin-gonic/gin"
)

func TestSwitchPiKVMNeedsAPassword(t *testing.T) {
	directory := t.TempDir()
	for file, name := range map[*string]string{&auth.AccountFile: "pwd", &systemChoice: "server.txt"} {
		original := *file
		t.Cleanup(func() { *file = original })
		*file = filepath.Join(directory, name)
	}
	rebooted := filepath.Join(directory, "rebooted")
	if err := os.WriteFile(filepath.Join(directory, "reboot"), []byte("#!/bin/sh\n: >"+rebooted+"\n"), 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", directory+":"+os.Getenv("PATH"))

	gin.SetMode(gin.TestMode)
	switchPiKVM := func() string {
		recorder := httptest.NewRecorder()
		c, _ := gin.CreateTestContext(recorder)
		c.Request = httptest.NewRequest("POST", "/", nil)
		(&Service{}).SwitchPiKVM(c)
		return recorder.Body.String()
	}

	if body := switchPiKVM(); !strings.Contains(body, `"code":-3`) {
		t.Fatalf("with the default password: %s", body)
	}
	if _, err := os.Stat(systemChoice); err == nil {
		t.Fatal("switched with the default password")
	}

	if err := os.WriteFile(auth.AccountFile, []byte("{}"), 0o600); err != nil {
		t.Fatal(err)
	}
	if body := switchPiKVM(); !strings.Contains(body, `"code":0`) {
		t.Fatalf("with a password: %s", body)
	}
	if choice, _ := os.ReadFile(systemChoice); string(choice) != "pikvm" {
		t.Fatalf("choice: %q", choice)
	}
	for range 50 {
		if _, err := os.Stat(rebooted); err == nil {
			return
		}
		time.Sleep(20 * time.Millisecond)
	}
	t.Fatal("no reboot")
}
