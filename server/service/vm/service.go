package vm

import (
	log "github.com/sirupsen/logrus"
	"github.com/warthog618/go-gpiocdev"

	"NanoKVM-Server/config"
)

type Service struct {
}

func NewService() *Service {
	// keep the buttons released from the start on
	conf := config.GetInstance().Hardware
	for _, name := range []string{conf.GPIOPower, conf.GPIOReset} {
		if _, err := gpioLine(name, gpiocdev.AsOutput(0)); err != nil {
			log.Errorf("failed to prepare gpio: %s", err)
		}
	}

	return &Service{}
}
