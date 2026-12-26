package hid

import (
	"bytes"
	"errors"
	"os"
	"path/filepath"
	"sync"
	"syscall"
	"time"

	log "github.com/sirupsen/logrus"
)

const fetchTime = 20 * time.Millisecond // a PC fetches every 1 to 10 ms

var (
	devices        = [3]string{HID0, HID1, HID2}
	suspendedFiles = "/sys/class/udc/*/device/gadget.0/suspended"
)

// output is the state of one of the devices. The kernel holds one report until the PC fetches it, but a
// PC that sleeps or starts does not fetch. Then only the newest report is kept here and sent when the PC
// fetches again, so that no key or button stays pressed there.
type output struct {
	last    []byte
	late    []byte
	sending bool
	failed  bool
}

// write hands a report to the PC. The caller holds the mutex of the device.
func (h *Hid) write(device int, report []byte) error {
	out := &h.outputs[device]

	// If the PC does not fetch, an attempt is enough: it asks a sleeping PC to wake up. Letting go of
	// everything must not wake it, for example when the page is closed
	letsGo := len(bytes.Trim(report, "\x00")) == 0 || Release(out.last) != nil && Release(report) == nil
	out.last = report
	err := os.ErrDeadlineExceeded
	if !letsGo || !Suspended() {
		err = h.writeOnce(device, report, out.late == nil)
	}
	if err != nil && !out.failed {
		log.Errorf("hid report not delivered: %s", err)
	}
	out.failed = err != nil

	if !errors.Is(err, os.ErrDeadlineExceeded) {
		out.late = nil
		return err
	}

	out.late = report
	if !out.sending {
		out.sending = true
		go h.sendLate(device)
	}
	return err
}

func (h *Hid) sendLate(device int) {
	mutex := [3]*sync.Mutex{&h.kbMutex, &h.mouseMutex, &h.mouseMutex}[device]
	out := &h.outputs[device]

	wait := 10 * time.Millisecond
	for sending := true; sending; {
		time.Sleep(wait)

		mutex.Lock()
		switch {
		case out.late == nil:
		case Suspended():
			// every write wakes the PC, so only new input writes while it sleeps
			wait = 100 * time.Millisecond
		default:
			// no waiting: if the PC falls asleep meanwhile, the kernel would wake it up
			wait = 10 * time.Millisecond
			if err := h.writeOnce(device, out.late, false); !errors.Is(err, os.ErrDeadlineExceeded) {
				out.late = nil
			}
		}
		sending = out.late != nil
		out.sending = sending
		mutex.Unlock()
	}
}

func (h *Hid) writeOnce(device int, report []byte, wait bool) error {
	file := [3]**os.File{&h.g0, &h.g1, &h.g2}[device]

	for attempt := 1; ; attempt++ {
		err := writeTo(*file, report, wait)
		if err == nil || errors.Is(err, os.ErrDeadlineExceeded) || attempt == 2 {
			return err
		}

		// It is not open, or the USB devices have been made anew since
		_ = (*file).Close()
		var openErr error
		if *file, openErr = os.OpenFile(devices[device], os.O_WRONLY, 0o666); openErr != nil {
			return errors.Join(err, openErr)
		}
	}
}

// writeTo waits until the PC has fetched the report before, or fails at once if it has not.
func writeTo(file *os.File, report []byte, wait bool) error {
	_ = file.SetWriteDeadline(time.Now().Add(fetchTime))
	if wait {
		_, err := file.Write(report)
		return err
	}

	conn, err := file.SyscallConn()
	if err != nil {
		return err
	}
	var result error
	err = conn.Write(func(fd uintptr) bool {
		_, result = syscall.Write(int(fd), report)
		return true
	})
	if result == syscall.EAGAIN {
		return os.ErrDeadlineExceeded
	}
	return errors.Join(err, result)
}

// Suspended tells whether the PC sleeps.
func Suspended() bool {
	files, _ := filepath.Glob(suspendedFiles)
	for _, file := range files {
		if state, _ := os.ReadFile(file); len(state) > 0 && state[0] == '1' {
			return true
		}
	}
	return false
}
