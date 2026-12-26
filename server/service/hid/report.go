package hid

import (
	"errors"
	"fmt"
	"os"
	"syscall"
)

// ReportWriter is valid only inside WithInputReports. Sharing the existing HID
// locks keeps browser reports and MCP shortcuts from interleaving mid-action.
type ReportWriter struct{ hid *Hid }

func (h *Hid) WithInputReports(action func(*ReportWriter) error) error {
	h.Lock()
	defer h.Unlock()
	if h.g0 == nil || h.g1 == nil || h.g2 == nil {
		h.OpenNoLock()
	}
	err := action(&ReportWriter{hid: h})
	if errors.Is(err, os.ErrClosed) || errors.Is(err, syscall.ENODEV) || errors.Is(err, syscall.ESHUTDOWN) {
		h.CloseNoLock()
		h.g0, h.g1, h.g2 = nil, nil, nil
	}
	return err
}

func (h *Hid) writeReport(device int, report []byte, size int) error {
	if len(report) != size {
		return fmt.Errorf("invalid HID report length: %d, want %d", len(report), size)
	}
	return h.write(device, report)
}

func (w *ReportWriter) WriteKeyboardReport(report []byte) error {
	return w.hid.writeReport(0, report, 8)
}

func (w *ReportWriter) WriteRelativeMouseReport(report []byte) error {
	return w.hid.writeReport(1, report, 4)
}

func (w *ReportWriter) WriteAbsoluteMouseReport(report []byte) error {
	return w.hid.writeReport(2, report, 6)
}
