// ページの代わり。公式のサーバーから映像と音声を受け取り、1件ごとに1行書く。
//
// 使い方: viewer 形式。形式はmjpeg、h264-direct、h264-webrtc、h265-direct、h265-webrtc、snapshotのどれか。
// WebRTCでは、標準入力に1行届くたびに、映像が壊れたことにしてキーフレームを頼む。
package main

import (
	"bufio"
	"bytes"
	"context"
	"encoding/binary"
	"encoding/json"
	"fmt"
	"io"
	"math"
	"math/cmplx"
	"mime/multipart"
	"net/http"
	"os"
	"strconv"
	"strings"

	"NanoKVM-Server/service/ai"
	"NanoKVM-Server/service/stream/opus"

	"github.com/gorilla/websocket"
	"github.com/pion/rtcp"
	"github.com/pion/webrtc/v4"
)

const address = "127.0.0.1/api/stream/"

type message struct {
	Event string `json:"event"`
	Data  string `json:"data"`
}

func check(err error) {
	if err != nil {
		fmt.Fprintln(os.Stderr, "viewer:", err)
		os.Exit(1)
	}
}

func main() {
	codec, transport, _ := strings.Cut(os.Args[1], "-")
	switch {
	case transport == "webrtc":
		watchWebRTC(codec)
	case transport == "direct":
		watchDirect(codec)
	case codec == "mjpeg":
		watchMJPEG()
	default:
		header, data, err := ai.CaptureSnapshotContext(context.Background(), ai.SnapshotRequest{Quality: 70})
		check(err)
		fmt.Println("status", header.RetCode)
		if header.OK {
			showPicture(data)
		}
	}
}

// vc8000e.rsが作ったフレームが欠けていないことを確かめて、中のJSONを書く
func showPicture(data []byte) {
	data = data[bytes.IndexByte(data, '{'):]
	var picture struct{ Size int }
	check(json.Unmarshal(data, &picture))
	if picture.Size != len(data) {
		check(fmt.Errorf("%d bytes instead of %d", len(data), picture.Size))
	}
	fmt.Println("picture", string(bytes.TrimSpace(data)))
}

func dial(path string) *websocket.Conn {
	socket, _, err := websocket.DefaultDialer.Dial("ws://"+address+path, nil)
	check(err)
	return socket
}

func watchDirect(codec string) {
	for socket := dial(codec + "/direct"); ; {
		_, data, err := socket.ReadMessage()
		check(err)
		// キーフレームかどうかの1バイトと、時刻の8バイトが前に付く
		showPicture(data[9:])
	}
}

func watchMJPEG() {
	response, err := http.Get("http://" + address + "mjpeg")
	check(err)
	for parts := multipart.NewReader(response.Body, "frame"); ; {
		part, err := parts.NextPart()
		check(err)
		size, err := strconv.Atoi(part.Header.Get("Content-Length"))
		check(err)
		data := make([]byte, size)
		_, err = io.ReadFull(part, data)
		check(err)
		showPicture(data)
	}
}

func watchWebRTC(codec string) {
	engine := &webrtc.MediaEngine{}
	for number, format := range []webrtc.RTPCodecCapability{
		{MimeType: "video/" + strings.ToUpper(codec), ClockRate: 90000},
		{MimeType: webrtc.MimeTypeOpus, ClockRate: opus.SampleRate, Channels: opus.Channels},
	} {
		parameters := webrtc.RTPCodecParameters{RTPCodecCapability: format, PayloadType: webrtc.PayloadType(96 + number)}
		check(engine.RegisterCodec(parameters, webrtc.NewRTPCodecType(format.MimeType[:5])))
	}
	api := webrtc.NewAPI(webrtc.WithMediaEngine(engine))

	socket := dial(codec + "/webrtc")
	peers := map[string]*webrtc.PeerConnection{}
	for _, name := range []string{"video", "audio"} {
		peer, err := api.NewPeerConnection(webrtc.Configuration{})
		check(err)
		peers[name] = peer
		receive := webrtc.RTPTransceiverInit{Direction: webrtc.RTPTransceiverDirectionRecvonly}
		_, err = peer.AddTransceiverFromKind(webrtc.NewRTPCodecType(name), receive)
		check(err)
		peer.OnTrack(func(track *webrtc.TrackRemote, _ *webrtc.RTPReceiver) {
			if name == "audio" {
				listen(track)
			} else {
				go askForKeys(peer, track)
				watchTrack(track, codec)
			}
		})
		gathered := webrtc.GatheringCompletePromise(peer)
		offer, err := peer.CreateOffer(nil)
		check(err)
		check(peer.SetLocalDescription(offer))
		<-gathered
		data, err := json.Marshal(peer.LocalDescription())
		check(err)
		check(socket.WriteJSON(message{name + "-offer", string(data)}))
	}
	for {
		var received message
		check(socket.ReadJSON(&received))
		name, kind, _ := strings.Cut(received.Event, "-")
		switch kind {
		case "answer":
			var answer webrtc.SessionDescription
			check(json.Unmarshal([]byte(received.Data), &answer))
			check(peers[name].SetRemoteDescription(answer))
		case "status":
			fmt.Println("status", received.Data)
		}
	}
}

func askForKeys(peer *webrtc.PeerConnection, track *webrtc.TrackRemote) {
	for lines := bufio.NewScanner(os.Stdin); lines.Scan(); {
		check(peer.WriteRTCP([]rtcp.Packet{&rtcp.PictureLossIndication{MediaSSRC: uint32(track.SSRC())}}))
	}
}

func watchTrack(track *webrtc.TrackRemote, codec string) {
	var frame []byte
	for {
		packet, _, err := track.ReadRTP()
		check(err)
		// 中身はNALか、その一部。前に付いている見出しの長さは、どちらかで違う
		header, divided := 1, packet.Payload[0]&31 == 28
		if codec == "h265" {
			header, divided = 2, packet.Payload[0]>>1&63 == 49
		}
		if divided {
			header++
		}
		frame = append(frame, packet.Payload[header:]...)
		if packet.Marker {
			showPicture(frame)
			frame = nil
		}
	}
}

// 20msごとに、左右の音の大きさと位相を書く。途切れると、位相がずれる。
func listen(track *webrtc.TrackRemote) {
	decoder := opus.NewDecoder()
	check(decoder.Init())
	for {
		packet, _, err := track.ReadRTP()
		check(err)
		samples, err := decoder.Decode(packet.Payload)
		check(err)
		left, leftPhase := tone(samples, 1000)
		right, rightPhase := tone(samples[2:], 500)
		fmt.Println("sound", left, leftPhase, right, rightPhase)
	}
}

// 片方のチャンネルに入っている、sound.rsの出す高さの音
func tone(samples []byte, frequency float64) (size, phase float64) {
	var sum complex128
	count := (len(samples) + 2) / 4
	for index := range count {
		value := float64(int16(binary.LittleEndian.Uint16(samples[4*index:])))
		sum += complex(value, 0) * cmplx.Rect(2, -2*math.Pi*frequency*float64(index)/opus.SampleRate)
	}
	return cmplx.Polar(sum / complex(float64(count), 0))
}
