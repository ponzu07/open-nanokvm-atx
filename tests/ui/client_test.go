package ui

import (
	"os"
	"strings"
	"sync"
	"testing"
	"time"
)

func TestMain(m *testing.M) {
	for range 100 {
		if _, err := GetUI(); err == nil {
			break
		}
		time.Sleep(100 * time.Millisecond)
	}
	os.Exit(m.Run())
}

func TestDisplay(t *testing.T) {
	rsp, err := GetUI()
	if err != nil {
		t.Fatal(err)
	}
	if rsp.SleepS != 3600 || !rsp.Direction || rsp.Sleep || rsp.UiType != "0.91 OLED" {
		t.Errorf("%+v", rsp)
	}
	// ページで選べる値
	for _, seconds := range []int{0, 15, 30, 60, 180, 300, 600, 1800, 3600} {
		if err := SetUI(seconds); err != nil {
			t.Fatal(err)
		}
		if rsp, err := GetUI(); err != nil || rsp.SleepS != seconds {
			t.Errorf("%d: %+v %v", seconds, rsp, err)
		}
	}
	if err := SetUI(-1); err == nil || !strings.Contains(err.Error(), "sleep_s") {
		t.Errorf("理由がない: %v", err)
	}
	file, _ := os.ReadFile("/etc/kvm/kvm_ui.toml")
	if !strings.HasPrefix(string(file), "[http_server]\nport = 65501\n") {
		t.Errorf("ほかの項目が残っていない:\n%s", file)
	}
}

func TestClock(t *testing.T) {
	for _, format := range []string{LvtimeFormat24H, LvtimeFormat12H} {
		if err := SetLvtime(format); err != nil {
			t.Fatal(err)
		}
		if rsp, err := GetLvtime(); err != nil || rsp.Format != format {
			t.Errorf("%s: %+v %v", format, rsp, err)
		}
	}
}

func TestLedStrip(t *testing.T) {
	want := LedStrip{Brightness: 50, Hor: 1, On: true, Ver: 2}
	rsp := SetLedStrip(map[string]any{"on": want.On, "hor": want.Hor, "ver": want.Ver, "brightness": want.Brightness})
	if rsp == nil || rsp.Status != "ok" {
		t.Fatalf("%+v", rsp)
	}
	if strip, err := GetLedStrip(); err != nil || *strip != want {
		t.Errorf("%+v %v", strip, err)
	}
}

func TestWhatThisModelLacks(t *testing.T) {
	if _, err := GetScreenOff(); !IsNotFound(err) {
		t.Error(err)
	}
	if _, err := GetDisplayPolicy(); !IsNotFound(err) {
		t.Error(err)
	}
}

func TestTwoUsersAtOnce(t *testing.T) {
	var users sync.WaitGroup
	for user := range 2 {
		users.Go(func() {
			for range 50 {
				if err := SetUI(15 * (user + 1)); err != nil {
					t.Error(err)
				}
				if rsp, err := GetUI(); err != nil || rsp.SleepS != 15 && rsp.SleepS != 30 {
					t.Errorf("%+v %v", rsp, err)
				}
			}
		})
	}
	users.Wait()
}
