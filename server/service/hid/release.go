package hid

import "bytes"

// Release returns the report that lets go of everything the given one holds down, or nil if it holds
// nothing.
func Release(report []byte) []byte {
	switch len(report) {
	case 8: // keyboard
		if len(bytes.Trim(report, "\x00")) > 0 {
			return make([]byte, 8)
		}
	case 4: // relative mouse
		if report[0] != 0 {
			return make([]byte, 4)
		}
	case 6: // absolute mouse: stay at the same place
		if report[0] != 0 {
			return append([]byte{0}, append(bytes.Clone(report[1:5]), 0)...)
		}
	}
	return nil
}
