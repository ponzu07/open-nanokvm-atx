package ws

import (
	"bytes"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/gorilla/websocket"
)

// connect returns the page's end of a connection and the client that serves it. Reports stay in the
// client's queues.
func connect(t *testing.T) (*websocket.Conn, *Client, chan error) {
	t.Helper()
	clients := make(chan *Client, 1)
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		conn, err := upgrader.Upgrade(w, r, nil)
		if err != nil {
			t.Error(err)
			return
		}
		clients <- &Client{ws: conn, keyboard: make(chan []byte, 200), mouse: make(chan []byte, 200)}
	}))
	t.Cleanup(server.Close)

	page, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http"), nil)
	if err != nil {
		t.Fatal(err)
	}
	client, ended := <-clients, make(chan error, 1)
	t.Cleanup(func() { _, _ = page.Close(), client.ws.Close() })
	go func() { ended <- client.Read() }()
	return page, client, ended
}

func send(t *testing.T, page *websocket.Conn, message ...byte) {
	t.Helper()
	if err := page.WriteMessage(websocket.BinaryMessage, message); err != nil {
		t.Fatal(err)
	}
}

func last(queue chan []byte) (report []byte) {
	for len(queue) > 0 {
		report = <-queue
	}
	return report
}

func waitForEnd(t *testing.T, ended chan error, within time.Duration) {
	t.Helper()
	select {
	case <-ended:
	case <-time.After(within):
		t.Fatal("the connection is still served")
	}
}

func TestLostConnectionLetsGoOfKeysAndButtons(t *testing.T) {
	page, client, ended := connect(t)
	send(t, page, KeyboardEvent, 2, 0, 4, 0, 0, 0, 0, 0)
	send(t, page, MouseEvent, 1, 0x10, 0x20, 0x30, 0x40, 1)
	_ = page.NetConn().Close()

	waitForEnd(t, ended, time.Second)
	if report := last(client.keyboard); !bytes.Equal(report, make([]byte, 8)) {
		t.Fatalf("keyboard: %v", report)
	}
	if report := last(client.mouse); !bytes.Equal(report, []byte{0, 0x10, 0x20, 0x30, 0x40, 0}) {
		t.Fatalf("mouse: %v", report)
	}
}

func TestHeartbeatIsAnswered(t *testing.T) {
	page, _, _ := connect(t)
	send(t, page, Heartbeat)
	_ = page.SetReadDeadline(time.Now().Add(time.Second))
	if _, message, err := page.ReadMessage(); err != nil || string(message) != `{"type":"heartbeat","data":""}` {
		t.Fatalf("%s, %v", message, err)
	}
}

func TestSilentPageLetsGoOfKeys(t *testing.T) {
	original := maxSilence
	t.Cleanup(func() { maxSilence = original })
	maxSilence = 300 * time.Millisecond

	page, client, ended := connect(t)
	send(t, page, KeyboardEvent, 0, 0, 4, 0, 0, 0, 0, 0)
	for range 4 { // the page is there, and somebody keeps the key down
		time.Sleep(100 * time.Millisecond)
		send(t, page, Heartbeat)
	}
	if len(client.keyboard) != 1 {
		t.Fatal("the key was released although the page answers")
	}

	waitForEnd(t, ended, time.Second)
	if report := last(client.keyboard); !bytes.Equal(report, make([]byte, 8)) {
		t.Fatalf("keyboard: %v", report)
	}
}

func TestSilentPageStaysConnectedWhileNothingIsHeld(t *testing.T) {
	original := maxSilence
	t.Cleanup(func() { maxSilence = original })
	maxSilence = 100 * time.Millisecond

	page, client, ended := connect(t)
	send(t, page, KeyboardEvent, 0, 0, 4, 0, 0, 0, 0, 0)
	send(t, page, KeyboardEvent, 0, 0, 0, 0, 0, 0, 0, 0)
	send(t, page, MouseEvent, 0, 0x10, 0x20, 0x30, 0x40, 0)
	time.Sleep(300 * time.Millisecond)
	select {
	case err := <-ended:
		t.Fatalf("disconnected: %v", err)
	default:
	}

	_ = page.Close()
	waitForEnd(t, ended, time.Second)
	if len(client.keyboard) != 2 || len(client.mouse) != 1 {
		t.Fatalf("%d and %d reports, but nothing was held", len(client.keyboard), len(client.mouse))
	}
}
