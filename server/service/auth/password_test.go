package auth

import (
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"NanoKVM-Server/middleware"

	"github.com/gin-gonic/gin"
)

func changePassword(t *testing.T, passwd string) string {
	t.Helper()
	bin := t.TempDir()
	if err := os.WriteFile(filepath.Join(bin, "passwd"), []byte("#!/bin/sh\n"+passwd), 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", bin+":"+os.Getenv("PATH"))

	gin.SetMode(gin.TestMode)
	recorder := httptest.NewRecorder()
	c, _ := gin.CreateTestContext(recorder)
	c.Request = httptest.NewRequest(http.MethodPost, "/api/auth/password", strings.NewReader(`{"username":"somebody","password":"new"}`))
	c.Request.Header.Set("Content-Type", "application/json")
	NewService().ChangePassword(c)
	return recorder.Body.String()
}

func TestChangePassword(t *testing.T) {
	original := AccountFile
	t.Cleanup(func() { AccountFile = original })
	AccountFile = filepath.Join(t.TempDir(), "pwd")
	if err := os.WriteFile(AccountFile, []byte("{}"), 0o644); err != nil {
		t.Fatal(err)
	}

	token, err := middleware.GenerateJWT("admin")
	if err != nil {
		t.Fatal(err)
	}

	if body := changePassword(t, "exit 1"); !strings.Contains(body, `"code":-5`) {
		t.Fatalf("answer although root's password was not changed: %s", body)
	}
	if content, _ := os.ReadFile(AccountFile); string(content) != "{}" {
		t.Fatalf("the old account is lost: %s", content)
	}
	if _, err := middleware.ParseJWT(token); err != nil {
		t.Fatalf("session ended without a new password: %s", err)
	}

	if body := changePassword(t, `read -r a; read -r b; [ "$a $b" = "new new" ]`); !strings.Contains(body, `"code":0`) {
		t.Fatalf("answer: %s", body)
	}
	if !CompareAccount("somebody", "new") {
		t.Fatal("the new password is refused")
	}
	if info, err := os.Stat(AccountFile); err != nil || info.Mode().Perm() != 0o600 {
		t.Fatalf("account file: %v %v", info, err)
	}
	if _, err := middleware.ParseJWT(token); err == nil {
		t.Fatal("a session from before the new password still works")
	}
}
