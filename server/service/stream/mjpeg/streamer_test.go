package mjpeg

import (
	"testing"
	"time"

	"NanoKVM-Server/service/stream"
)

func TestSlowViewerHoldsNobodyUpAndGetsTheNewestPicture(t *testing.T) {
	frames, done := make(chan stream.VideoFrame), make(chan struct{})
	last := newest(frames, done)
	for number := range int64(5) { // nobody reads the pictures
		select {
		case frames <- stream.VideoFrame{Timestamp: number}:
		case <-time.After(time.Second):
			t.Fatal("the viewer holds up the hub")
		}
	}
	if frame := <-last; frame.Timestamp < 3 { // the last one may still be on its way
		t.Fatalf("picture %d of 4", frame.Timestamp)
	}

	close(done)
	for {
		select {
		case _, ok := <-last:
			if !ok {
				return
			}
		case <-time.After(time.Second):
			t.Fatal("the goroutine stays")
		}
	}
}
