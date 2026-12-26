package assistant

import (
	"NanoKVM-Server/proto"
	"bufio"
	"os"

	"github.com/gin-gonic/gin"
	log "github.com/sirupsen/logrus"
)

const Requirements = "/tmp/requirements.txt"

func (s *Service) Install(c *gin.Context) {
	var rsp proto.Response

	if err := createRequirements(); err != nil {
		rsp.ErrRsp(c, -1, "failed to create requirements")
		return
	}

	rsp.OkRsp(c)
}

func createRequirements() error {
	requirements := []string{
		"Flask",
		"Flask-SocketIO",
		"openai",
	}

	file, err := os.OpenFile(Requirements, os.O_CREATE|os.O_WRONLY|os.O_TRUNC, 0644)
	if err != nil {
		log.Errorf("Failed to open requirements.txt: %v", err)
		return err
	}
	defer func() {
		_ = file.Close()
	}()

	writer := bufio.NewWriter(file)
	defer func() {
		_ = writer.Flush()
	}()

	for _, requirement := range requirements {
		_, err := writer.WriteString(requirement + "\n")
		if err != nil {
			log.Errorf("Failed to write to requirements.txt: %v", err)
			return err
		}
	}

	log.Debugf("Created requirements.txt")
	return nil
}
