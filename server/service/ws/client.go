package ws

import (
	"encoding/json"
	"time"

	"NanoKVM-Server/service/hid"
	"NanoKVM-Server/service/vm/jiggler"

	"github.com/gorilla/websocket"
	log "github.com/sirupsen/logrus"
)

const (
	Heartbeat = iota
	KeyboardEvent
	MouseEvent
)

// The page sends something at least every 10 s. If it falls silent while it holds a key or a button, its
// network is gone, and the PC must not repeat the key until TCP gives up.
var maxSilence = 15 * time.Second

func NewClient(ws *websocket.Conn) *Client {
	client := &Client{
		ws:            ws,
		hid:           hid.GetHid(),
		keyboard:      make(chan []byte, 200),
		mouse:         make(chan []byte, 200),
		lastHeartbeat: time.Time{},
	}

	client.hid.Open()

	return client
}

func (c *Client) Start() {
	defer c.Close()

	go c.hid.Keyboard(c.keyboard)
	go c.hid.Mouse(c.mouse)

	_ = c.Read()
}

func (c *Client) Read() error {
	var keyboard, mouse []byte // the last reports
	defer func() {
		if up := hid.Release(keyboard); up != nil {
			c.keyboard <- up
		}
		if up := hid.Release(mouse); up != nil {
			c.mouse <- up
		}
	}()

	for {
		var deadline time.Time
		if hid.Release(keyboard) != nil || hid.Release(mouse) != nil {
			deadline = time.Now().Add(maxSilence)
		}
		_ = c.ws.SetReadDeadline(deadline)

		messageType, data, err := c.ws.ReadMessage()
		if err != nil {
			return err
		}

		log.Debugf("received message %d: %v", messageType, data)
		if len(data) == 0 {
			log.Debug("ignore empty websocket message")
			continue
		}

		switch data[0] {
		case Heartbeat:
			c.UpdateHeartbeat()
			_ = c.Write("heartbeat", "") // tells the page that the connection works
		case KeyboardEvent:
			keyboard = data[1:]
			writeQueue(c.keyboard, keyboard)
		case MouseEvent:
			mouse = data[1:]
			writeQueue(c.mouse, mouse)
		}
	}
}

func (c *Client) Write(event string, data string) error {
	message := &Message{
		Type: event,
		Data: data,
	}

	messageByte, err := json.Marshal(message)
	if err != nil {
		log.Errorf("failed to marshal message: %s", err)
		return err
	}

	c.mutex.Lock()
	defer c.mutex.Unlock()

	_ = c.ws.SetWriteDeadline(time.Now().Add(10 * time.Second))
	return c.ws.WriteMessage(websocket.TextMessage, messageByte)
}

func (c *Client) UpdateHeartbeat() {
	c.mutex.Lock()
	defer c.mutex.Unlock()
	c.lastHeartbeat = time.Now()
}

func (c *Client) Close() {
	c.closeOnce.Do(func() {
		_ = c.ws.Close()

		close(c.keyboard)
		close(c.mouse)

		log.Debug("websocket disconnected")
	})
}

func writeQueue(queue chan []byte, data []byte) {
	queue <- data
	jiggler.GetJiggler().Update()
}
