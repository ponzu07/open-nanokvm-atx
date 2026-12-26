package common

import (
	"testing"
	"time"
)

func newTestStallGuard(now *time.Time, stable *bool) *EncoderStallGuard {
	g := NewEncoderStallGuard()
	g.now = func() time.Time { return *now }
	g.signalStable = func() bool { return *stable }
	return g
}

// failFor keeps reading at 120Hz without frames and reports whether a reset was requested.
func failFor(g *EncoderStallGuard, now *time.Time, d time.Duration) bool {
	end := now.Add(d)
	for now.Before(end) {
		*now = now.Add(time.Second / 120)
		if g.Observe(-1) {
			return true
		}
	}
	return false
}

func TestEncoderStallGuardResetsWhenStableInputYieldsNoFrames(t *testing.T) {
	now := time.Date(2026, 10, 5, 0, 0, 0, 0, time.UTC)
	stable := true
	g := newTestStallGuard(&now, &stable)

	g.Observe(3)
	if failFor(g, &now, encoderStallTimeout-encoderStallCheck) {
		t.Fatal("reset before the stall timeout")
	}
	if !failFor(g, &now, 2*encoderStallCheck+time.Second) {
		t.Fatal("did not reset after the stall timeout")
	}

	// The reconnected encoder gets the holdoff plus a fresh timeout.
	if failFor(g, &now, encoderResetHoldoff+encoderStallTimeout-encoderStallCheck) {
		t.Fatal("reset again before the holdoff and timeout passed")
	}
	if !failFor(g, &now, 2*encoderStallCheck+time.Second) {
		t.Fatal("did not reset again while frames were still missing")
	}
}

func TestEncoderStallGuardIgnoresMissingSignal(t *testing.T) {
	now := time.Date(2026, 10, 5, 0, 0, 0, 0, time.UTC)
	stable := false
	g := newTestStallGuard(&now, &stable)

	if failFor(g, &now, time.Minute) {
		t.Fatal("reset while the HDMI signal was missing")
	}

	// The signal returns but must stay stable for the full timeout.
	stable = true
	if failFor(g, &now, encoderStallTimeout-encoderStallCheck) {
		t.Fatal("reset before the signal was stable long enough")
	}
	if !failFor(g, &now, 2*encoderStallCheck+time.Second) {
		t.Fatal("did not reset once the signal was stable long enough")
	}
}

func TestEncoderStallGuardKeepsRunningWhileFramesArrive(t *testing.T) {
	now := time.Date(2026, 10, 5, 0, 0, 0, 0, time.UTC)
	stable := true
	g := newTestStallGuard(&now, &stable)

	// Polling at 120Hz against a 60fps encoder fails every other read.
	for i := 0; i < 120*60; i++ {
		now = now.Add(time.Second / 120)
		result := -1
		if i%2 == 0 {
			result = 4
		}
		if g.Observe(result) {
			t.Fatalf("reset after %s of normal streaming", time.Duration(i)*time.Second/120)
		}
	}
}
