package vm

import (
	"os"
	"os/exec"

	"NanoKVM-Server/proto"
	"NanoKVM-Server/service/auth"

	"github.com/gin-gonic/gin"
	log "github.com/sirupsen/logrus"
)

// The stock system in the other slot shares /etc/kvm and must not follow this choice.
var systemChoice = "/etc/open-nanokvm-atx/server.txt"

func (s *Service) SwitchPiKVM(c *gin.Context) {
	var rsp proto.Response

	// PiKVM uses the account of this page and has no default one
	if _, err := os.Stat(auth.AccountFile); err != nil {
		rsp.ErrRsp(c, -3, "change the default password first")
		return
	}

	file := systemChoice
	data := []byte("pikvm")

	if err := os.WriteFile(file, data, 0o644); err != nil {
		rsp.ErrRsp(c, -1, "operation failed")
		log.Errorf("failed to write %s: %s", file, err)
		return
	}

	if err := reboot(); err != nil {
		rsp.ErrRsp(c, -2, "reboot failed")
		return
	}

	rsp.OkRsp(c)
	log.Debug("switch system to PiKVM")
}

func (s *Service) Reboot(c *gin.Context) {
	var rsp proto.Response

	if err := reboot(); err != nil {
		rsp.ErrRsp(c, -1, "operation failed")
		return
	}

	rsp.OkRsp(c)
	log.Debug("system rebooted")
}

func reboot() error {
	log.Println("reboot system...")

	err := exec.Command("reboot").Start()
	if err != nil {
		log.Errorf("failed to reboot: %s", err)
		return err
	}

	return nil
}
