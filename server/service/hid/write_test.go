package hid

import (
	"bytes"
	"errors"
	"os"
	"path/filepath"
	"syscall"
	"testing"
	"time"
)

var (
	keyDown = []byte{0, 0, 0x2c, 0, 0, 0, 0, 0}
	keyUp   = make([]byte, 8)
)

// onePacketPipe behaves like the kernel's side of /dev/hidg0: it takes one report and refuses the next
// until the first one has been read.
func onePacketPipe(t *testing.T) (pc, device *os.File) {
	t.Helper()
	var fds [2]int
	if err := syscall.Pipe2(fds[:], syscall.O_NONBLOCK|syscall.O_DIRECT|syscall.O_CLOEXEC); err != nil {
		t.Fatal(err)
	}
	const setPipeSize = 1031 // F_SETPIPE_SZ
	if _, _, err := syscall.Syscall(syscall.SYS_FCNTL, uintptr(fds[1]), setPipeSize, uintptr(os.Getpagesize())); err != 0 {
		t.Fatal(err)
	}
	pc, device = os.NewFile(uintptr(fds[0]), "pc"), os.NewFile(uintptr(fds[1]), "device")
	t.Cleanup(func() { _, _ = pc.Close(), device.Close() })
	return pc, device
}

func fetch(t *testing.T, pc *os.File, within time.Duration) []byte {
	t.Helper()
	report := make([]byte, 64)
	_ = pc.SetReadDeadline(time.Now().Add(within))
	n, err := pc.Read(report)
	if errors.Is(err, os.ErrDeadlineExceeded) {
		return nil
	}
	if err != nil {
		t.Fatal(err)
	}
	return report[:n]
}

// setSuspended replaces the kernel's file and returns a function that changes it.
func setSuspended(t *testing.T, state string) func(string) {
	t.Helper()
	original := suspendedFiles
	t.Cleanup(func() { suspendedFiles = original })
	suspendedFiles = filepath.Join(t.TempDir(), "suspended")
	set := func(state string) {
		if err := os.WriteFile(suspendedFiles, []byte(state+"\n"), 0o600); err != nil {
			t.Fatal(err)
		}
	}
	set(state)
	return set
}

func TestEveryReportReachesAPCThatFetches(t *testing.T) {
	setSuspended(t, "0")
	pc, device := onePacketPipe(t)
	h := &Hid{g0: device}

	go func() {
		for key := range byte(20) {
			h.WriteHid0([]byte{0, 0, key, 0, 0, 0, 0, 0})
		}
	}()
	for key := range byte(20) {
		time.Sleep(2 * time.Millisecond)
		if report := fetch(t, pc, time.Second); len(report) != 8 || report[2] != key {
			t.Fatalf("report %d: %v", key, report)
		}
	}
}

func TestNewestReportReachesAPCThatDidNotFetch(t *testing.T) {
	setSuspended(t, "0")
	pc, device := onePacketPipe(t)
	h := &Hid{g0: device}

	h.WriteHid0(keyDown)
	for key := byte(4); key < 100; key++ {
		h.WriteHid0([]byte{0, 0, key, 0, 0, 0, 0, 0})
	}
	h.WriteHid0(keyUp)

	if report := fetch(t, pc, time.Second); !bytes.Equal(report, keyDown) {
		t.Fatalf("first report: %v", report)
	}
	if report := fetch(t, pc, time.Second); !bytes.Equal(report, keyUp) {
		t.Fatalf("second report: %v, the key stays pressed", report)
	}
	if report := fetch(t, pc, 100*time.Millisecond); report != nil {
		t.Fatalf("third report: %v", report)
	}

	h.WriteHid0(keyDown)
	if report := fetch(t, pc, 10*time.Millisecond); !bytes.Equal(report, keyDown) {
		t.Fatalf("report after the PC fetches again: %v", report)
	}
}

func TestOnlyNewInputWritesWhileThePCSleeps(t *testing.T) {
	suspended := setSuspended(t, "1")
	pc, device := onePacketPipe(t)
	h := &Hid{g0: device}

	h.WriteHid0(keyDown)
	h.WriteHid0(keyUp) // late
	if report := fetch(t, pc, time.Second); !bytes.Equal(report, keyDown) {
		t.Fatalf("first report: %v", report)
	}
	if report := fetch(t, pc, 300*time.Millisecond); report != nil {
		t.Fatalf("%v was written without new input", report)
	}

	h.WriteHid0(keyDown)
	if report := fetch(t, pc, 10*time.Millisecond); !bytes.Equal(report, keyDown) {
		t.Fatalf("new input did not write: %v", report)
	}

	h.WriteHid0(keyDown)
	h.WriteHid0(keyUp) // late
	_ = fetch(t, pc, time.Second)
	suspended("0")
	if report := fetch(t, pc, time.Second); !bytes.Equal(report, keyUp) {
		t.Fatalf("report after waking up: %v, the key stays pressed", report)
	}

	h.WriteHid0(keyDown)
	_ = fetch(t, pc, time.Second)
	suspended("1")
	h.WriteHid0(keyUp)
	if report := fetch(t, pc, 300*time.Millisecond); report != nil {
		t.Fatalf("letting go of the key (%v) woke the PC", report)
	}
	suspended("0")
	if report := fetch(t, pc, time.Second); !bytes.Equal(report, keyUp) {
		t.Fatalf("report after waking up: %v, the key stays pressed", report)
	}
}

// The report of the absolute mouse holds the place too, so it is never empty.
func TestLettingGoOfAButtonDoesNotWakeThePC(t *testing.T) {
	suspended := setSuspended(t, "0")
	pc, device := onePacketPipe(t)
	h := &Hid{g2: device}

	h.WriteHid2([]byte{1, 0, 64, 0, 64, 0})
	_ = fetch(t, pc, time.Second)
	suspended("1")
	h.WriteHid2([]byte{0, 0, 64, 0, 64, 0})
	if report := fetch(t, pc, 300*time.Millisecond); report != nil {
		t.Fatalf("letting go of the button (%v) woke the PC", report)
	}
	suspended("0")
	if report := fetch(t, pc, time.Second); len(report) != 6 || report[0] != 0 {
		t.Fatalf("report after waking up: %v, the button stays pressed", report)
	}

	suspended("1")
	h.WriteHid2([]byte{0, 0, 32, 0, 32, 0})
	if report := fetch(t, pc, time.Second); len(report) != 6 {
		t.Fatalf("report %v: moving the mouse did not wake the PC", report)
	}
}

// While a write waits, the PC may fall asleep, and the kernel would wake it up again.
func TestNothingWaitsForAPCThatDoesNotFetch(t *testing.T) {
	setSuspended(t, "0")
	pc, device := onePacketPipe(t)
	h := &Hid{g0: device}

	h.WriteHid0(keyDown)
	h.WriteHid0(keyUp) // late
	start := time.Now()
	for range 200 {
		h.WriteHid0(keyUp)
	}
	if took := time.Since(start); took > 500*time.Millisecond {
		t.Fatalf("200 attempts took %s", took)
	}
	waiting := 0
	for range 100 {
		time.Sleep(time.Millisecond)
		if h.kbMutex.TryLock() {
			h.kbMutex.Unlock()
		} else {
			waiting++
		}
	}
	if waiting > 20 {
		t.Fatalf("the late report was waiting at %d of 100 moments", waiting)
	}
	if first, second := fetch(t, pc, time.Second), fetch(t, pc, time.Second); !bytes.Equal(first, keyDown) || !bytes.Equal(second, keyUp) {
		t.Fatalf("reports: %v %v", first, second)
	}
}

func TestReportsOfMCPAreKeptToo(t *testing.T) {
	setSuspended(t, "0")
	pc, device := onePacketPipe(t)
	_, relative := onePacketPipe(t)
	_, absolute := onePacketPipe(t)
	h := &Hid{g0: device, g1: relative, g2: absolute}

	err := h.WithInputReports(func(writer *ReportWriter) error {
		if err := writer.WriteKeyboardReport(keyDown); err != nil {
			t.Fatal(err)
		}
		return writer.WriteKeyboardReport(keyUp)
	})
	if !errors.Is(err, os.ErrDeadlineExceeded) {
		t.Fatalf("answer to the client: %v", err)
	}
	if first, second := fetch(t, pc, time.Second), fetch(t, pc, time.Second); !bytes.Equal(first, keyDown) || !bytes.Equal(second, keyUp) {
		t.Fatalf("reports: %v %v", first, second)
	}
}

func TestWriteOpensDevicesThatWereMadeAnew(t *testing.T) {
	original := devices
	t.Cleanup(func() { devices = original })
	devices[0] = filepath.Join(t.TempDir(), "hidg0")
	h := &Hid{}

	h.WriteHid0(keyDown) // no USB devices yet

	if err := os.WriteFile(devices[0], nil, 0o600); err != nil {
		t.Fatal(err)
	}
	h.WriteHid0(keyDown) // the first report after that arrives
	_ = h.g0.Close()
	h.WriteHid0(keyUp) // as does the first one after a restart
	if written, _ := os.ReadFile(devices[0]); !bytes.Equal(written, keyUp) {
		t.Fatalf("written: %v", written)
	}
}
