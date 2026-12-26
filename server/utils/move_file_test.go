package utils

import (
	"errors"
	"os"
	"path/filepath"
	"syscall"
	"testing"
)

func TestMoveFileAcrossMounts(t *testing.T) {
	other, err := os.MkdirTemp("/dev/shm", "move-file-")
	if err != nil {
		t.Skipf("no second mount: %s", err)
	}
	defer func() { _ = os.RemoveAll(other) }()

	src, dst := filepath.Join(other, "program"), filepath.Join(t.TempDir(), "bin", "program")
	if err := os.WriteFile(src, []byte("new"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(filepath.Dir(dst), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(dst, []byte("old and longer"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := os.Rename(src, dst); !errors.Is(err, syscall.EXDEV) {
		t.Skipf("the directories are on one mount: %v", err)
	}

	if err := MoveFile(src, dst); err != nil {
		t.Fatal(err)
	}
	content, _ := os.ReadFile(dst)
	info, err := os.Stat(dst)
	if err != nil || string(content) != "new" || info.Mode().Perm() != 0o755 {
		t.Fatalf("moved file: %q %v %v", content, info, err)
	}
	if _, err := os.Stat(src); !os.IsNotExist(err) {
		t.Fatalf("the source is still there: %v", err)
	}
}
