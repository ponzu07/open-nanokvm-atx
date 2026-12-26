package assistant

import (
	"NanoKVM-Server/proto"
	"NanoKVM-Server/service/hid"
	"bytes"
	"net"
	"os"
	"os/exec"
	"sync"
	"syscall"
	"time"

	"github.com/gin-gonic/gin"
	log "github.com/sirupsen/logrus"
)

var startMutex sync.Mutex

func (s *Service) Start(ctx *gin.Context) {
	var rsp proto.Response

	startMutex.Lock()
	defer startMutex.Unlock()

	output, _ := exec.Command("sh", "-c", "ps -ef | grep cua").CombinedOutput()
	if bytes.Contains(output, []byte("cua_webapp.py")) {
		rsp.OkRspWithData(ctx, gin.H{
			"status": "running",
			"code":   0,
		})
		log.Debugf("%s already running", "cua")
		return
	}

	sockets, err := syscall.Socketpair(syscall.AF_UNIX, syscall.SOCK_SEQPACKET|syscall.SOCK_CLOEXEC, 0)
	if err != nil {
		rsp.ErrRsp(ctx, -1, "Failed to start python server")
		log.Errorf("Failed to start python server: %v", err)
		return
	}
	reports := os.NewFile(uintptr(sockets[0]), "reports")
	theirs := os.NewFile(uintptr(sockets[1]), "reports")

	cmd := exec.Command("sh", "-c", "python /kvmapp/cua/cua_webapp.py")
	cmd.Stderr = os.Stderr
	cmd.ExtraFiles = []*os.File{theirs}
	err = cmd.Start()
	_ = theirs.Close()
	go passReports(reports, writeReport)
	if err != nil {
		rsp.ErrRsp(ctx, -1, "Failed to start python server")
		log.Errorf("Failed to start python server: %v", err)
		return
	}

	ended := make(chan error, 1)
	go func() { ended <- cmd.Wait() }()

	for {
		if conn, err := net.Dial("unix", socketFile); err == nil {
			_ = conn.Close()
			rsp.OkRspWithData(ctx, gin.H{
				"status": "starting",
				"code":   0,
			})
			return
		}

		select {
		case err := <-ended:
			rsp.ErrRsp(ctx, -2, "Failed to start python server")
			log.Errorf("Failed to start python server: %v", err)
			return
		case <-time.After(200 * time.Millisecond):
		}
	}
}

// passReports hands the assistant's reports to the PC the same way as those of the page. When the
// assistant ends, it lets go of what the last ones held down.
func passReports(file *os.File, write func([]byte)) {
	defer func() { _ = file.Close() }()

	last := map[int][]byte{} // by length, that is by device
	buffer := make([]byte, 64)
	for {
		n, err := file.Read(buffer)
		if err != nil {
			break
		}
		last[n] = bytes.Clone(buffer[:n])
		write(last[n])
	}

	for _, report := range last {
		write(hid.Release(report))
	}
}

func writeReport(report []byte) {
	h := hid.GetHid()

	switch len(report) {
	case 8:
		h.WriteHid0(report)
	case 4:
		h.WriteHid1(report)
	case 6:
		h.WriteHid2(report)
	}
}
