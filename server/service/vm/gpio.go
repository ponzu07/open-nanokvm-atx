package vm

import (
	"fmt"
	"sync"
	"time"

	"github.com/gin-gonic/gin"
	log "github.com/sirupsen/logrus"
	"github.com/warthog618/go-gpiocdev"

	"NanoKVM-Server/config"
	"NanoKVM-Server/proto"
)

// The longest press that the page offers. The request holds the button down for as long as it takes.
const maxPressTime = 30 * 1000 // ms

func (s *Service) SetGpio(c *gin.Context) {
	var req proto.SetGpioReq
	var rsp proto.Response

	if err := proto.ParseFormRequest(c, &req); err != nil {
		rsp.ErrRsp(c, -1, fmt.Sprintf("invalid arguments: %s", err))
		return
	}

	device := ""
	conf := config.GetInstance().Hardware

	switch req.Type {
	case "power":
		device = conf.GPIOPower
	case "reset":
		device = conf.GPIOReset
	default:
		rsp.ErrRsp(c, -2, fmt.Sprintf("invalid power event: %s", req.Type))
		return
	}

	if req.Duration > maxPressTime {
		rsp.ErrRsp(c, -1, "invalid arguments: pressed for too long")
		return
	}

	var duration time.Duration
	if req.Duration > 0 {
		duration = time.Duration(req.Duration) * time.Millisecond
	} else {
		duration = 800 * time.Millisecond
	}

	if err := writeGpio(device, duration); err != nil {
		rsp.ErrRsp(c, -3, fmt.Sprintf("operation failed: %s", err))
		return
	}

	log.Debugf("gpio %s set successfully", device)
	rsp.OkRsp(c)
}

func (s *Service) GetGpio(c *gin.Context) {
	var rsp proto.Response

	conf := config.GetInstance().Hardware

	pwr, err := readGpio(conf.GPIOPowerLED)
	if err != nil {
		rsp.ErrRsp(c, -2, fmt.Sprintf("failed to read power led: %s", err))
		return
	}

	data := &proto.GetGpioRsp{
		PWR: pwr,
		HDD: false,
	}
	rsp.OkRspWithData(c, data)
}

// Requested lines, by name. They stay requested, so that a line never changes hands or level.
var (
	gpioLines = map[string]*gpiocdev.Line{}
	gpioMutex sync.Mutex
)

func gpioLine(name string, option gpiocdev.LineReqOption) (*gpiocdev.Line, error) {
	gpioMutex.Lock()
	defer gpioMutex.Unlock()

	if line, ok := gpioLines[name]; ok {
		return line, nil
	}

	chip, offset, err := gpiocdev.FindLine(name)
	if err != nil {
		return nil, fmt.Errorf("find %s: %w", name, err)
	}

	line, err := gpiocdev.RequestLine(chip, offset, gpiocdev.WithConsumer("nanokvm"), option)
	if err != nil {
		return nil, fmt.Errorf("request %s: %w", name, err)
	}

	gpioLines[name] = line
	return line, nil
}

func writeGpio(name string, duration time.Duration) error {
	line, err := gpioLine(name, gpiocdev.AsOutput(0))
	if err != nil {
		log.Errorf("write gpio failed: %s", err)
		return err
	}

	if err := line.SetValue(1); err != nil {
		log.Errorf("write gpio %s failed: %s", name, err)
		return err
	}

	time.Sleep(duration)

	if err := line.SetValue(0); err != nil {
		log.Errorf("write gpio %s failed: %s", name, err)
		return err
	}

	return nil
}

// The PC pulls the lines of its LEDs low while they are lit.
func readGpio(name string) (bool, error) {
	line, err := gpioLine(name, gpiocdev.AsInput)
	if err != nil {
		return false, err
	}

	value, err := line.Value()
	if err != nil {
		log.Errorf("read gpio %s failed: %s", name, err)
		return false, err
	}

	return value == 0, nil
}
