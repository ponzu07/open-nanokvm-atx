package opus

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestMicrophoneComesBackWhenThePCRecordsLater(t *testing.T) {
	// aplay ends by itself when nobody on the PC records
	directory := t.TempDir()
	starts := filepath.Join(directory, "starts")
	if err := os.WriteFile(filepath.Join(directory, "aplay"), []byte("#!/bin/sh\necho >>"+starts+"\nhead -c 1000 >/dev/null\n"), 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", directory+":"+os.Getenv("PATH"))

	player := GetAudioInputPlayer()
	if err := player.Start(); err != nil {
		t.Fatal(err)
	}
	silence := []byte{0xfc, 0xff, 0xfe} // 20 ms of Opus
	for range 75 {
		_ = player.DecodeAndWrite(silence)
		time.Sleep(20 * time.Millisecond)
	}

	player.Stop()
	time.Sleep(1100 * time.Millisecond)
	_ = player.DecodeAndWrite(silence)
	if player.IsActive() {
		t.Error("runs after the microphone was switched off")
	}

	data, err := os.ReadFile(starts)
	if err != nil {
		t.Fatal(err)
	}
	if n := strings.Count(string(data), "\n"); n != 2 {
		t.Errorf("%d starts within 1.5 s, want 2", n)
	}
}
