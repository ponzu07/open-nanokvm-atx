package kvmadmin

import (
	"NanoKVM-Server/utils"
	"os"

	log "github.com/sirupsen/logrus"
)

const Kvmadmin = "kvmadmin.service"

// The program is a part of this firmware. "Installed" means that it has its data directory, which the service
// makes when it starts.
var ConfigDir = "/etc/kvmadmin" // replaced by tests only

func isInstalled() bool {
	_, err := os.Stat(ConfigDir)
	return err == nil
}

func install() error {
	return utils.StartService(Kvmadmin, true)
}

func uninstall() error {
	if !isInstalled() {
		log.Debugf("kvmadmin is not installed")
		return nil
	}

	// A running program would write its data again.
	if err := utils.StopService(Kvmadmin, true); err != nil {
		return err
	}

	return os.RemoveAll(ConfigDir)
}
