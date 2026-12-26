package common

import (
	"os"
	"strings"
	"sync"
	"time"

	log "github.com/sirupsen/logrus"
)

const (
	LT6911StatusPath = "/proc/lt6911_info/status"

	encoderStallTimeout = 3 * time.Second
	encoderStallCheck   = time.Second
	// The reconnected encoder gets this long on top of the timeout before
	// another reset, so a slow restart cannot turn into a reset loop.
	encoderResetHoldoff = 5 * time.Second
)

// EncoderStallGuard detects an encoder that yields no frames while the HDMI
// input is stable. The video reader then closes the video stream so the next
// read reconnects to a fresh encoder.
type EncoderStallGuard struct {
	mu          sync.Mutex
	lastOK      time.Time
	lastCheck   time.Time
	stableSince time.Time

	now          func() time.Time
	signalStable func() bool
}

func NewEncoderStallGuard() *EncoderStallGuard {
	return &EncoderStallGuard{
		now:          time.Now,
		signalStable: isSignalStable,
	}
}

// Observe records one read result and reports whether the encoder must be reset now.
func (g *EncoderStallGuard) Observe(result int) bool {
	g.mu.Lock()
	defer g.mu.Unlock()

	now := g.now()
	if result >= 0 {
		g.lastOK = now
		return false
	}
	if g.lastOK.IsZero() {
		g.lastOK = now
	}

	if now.Sub(g.lastCheck) < encoderStallCheck {
		return false
	}
	g.lastCheck = now

	if !g.signalStable() {
		g.stableSince = time.Time{}
		return false
	}
	if g.stableSince.IsZero() {
		g.stableSince = now
	}

	if now.Sub(g.stableSince) < encoderStallTimeout || now.Sub(g.lastOK) < encoderStallTimeout {
		return false
	}

	log.Warnf("no video frames for %s while HDMI input is stable, resetting the encoder",
		now.Sub(g.lastOK).Round(time.Second))

	g.lastOK = now.Add(encoderResetHoldoff)
	g.stableSince = time.Time{}
	return true
}

func isSignalStable() bool {
	data, err := os.ReadFile(LT6911StatusPath)
	if err != nil {
		return false
	}
	if strings.TrimSpace(string(data)) != "stable" {
		return false
	}

	return readSize(WidthPath) > 0 && readSize(HeightPath) > 0
}
