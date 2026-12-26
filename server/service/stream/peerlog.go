package stream

import (
	"fmt"

	"github.com/gin-gonic/gin"
	"github.com/pion/webrtc/v4"
)

// PeerLabel names a WebRTC viewer for the logs. Behind Cloudflare the direct
// peer is the tunnel, so the address Cloudflare reports comes first. The
// header is only logged, never trusted for access control.
func PeerLabel(c *gin.Context) string {
	direct := c.Request.RemoteAddr
	if ip := c.GetHeader("CF-Connecting-IP"); ip != "" {
		return fmt.Sprintf("%s via %s", ip, direct)
	}
	return direct
}

// SelectedPair tells which ICE path carries the media: host (direct), srflx
// (through NAT) or relay (TURN).
func SelectedPair(pc *webrtc.PeerConnection) string {
	for _, sender := range pc.GetSenders() {
		transport := sender.Transport()
		if transport == nil {
			continue
		}
		pair, err := transport.ICETransport().GetSelectedCandidatePair()
		if err != nil || pair == nil {
			continue
		}
		return fmt.Sprintf("local %s/%s, remote %s/%s",
			pair.Local.Typ, pair.Local.Protocol, pair.Remote.Typ, pair.Remote.Protocol)
	}
	return "no selected pair"
}
