package application

import (
	"bufio"
	"encoding/json"
	"errors"
	"os"
	"os/exec"
	"strconv"
	"strings"
	"time"
)

// A system package is one signed file with the whole release: boot loader, kernel, programs, this server and
// its page. The server does not look into it. The command line tool checks the signature and writes the
// release next to the running one, and the boot loader tries it once.
const artifactSystem artifactKind = "system"

// replaced by tests only
var (
	systemTool = "/usr/sbin/open-nanokvm-atx"
	bootIDPath = "/proc/sys/kernel/random/boot_id"
)

func inspectSystemPackage(path string) (artifactInspection, error) {
	var found struct {
		Version       string `json:"version"`
		ExpandedBytes uint64 `json:"expandedBytes"`
	}
	if err := askSystemTool(&found, "inspect", path); err != nil {
		return artifactInspection{}, err
	}
	if !validArtifactVersion(found.Version) {
		return artifactInspection{}, errors.New("invalid version of the update package")
	}
	return artifactInspection{Kind: artifactSystem, Version: found.Version, ExpandedBytes: found.ExpandedBytes}, nil
}

// installSystemPackage writes the release. The restart, which starts it, is up to the caller.
func installSystemPackage(path string, report func(int)) error {
	return runSystemTool(func(line string) {
		if percent, err := strconv.Atoi(line); err == nil {
			report(percent)
		}
	}, "update", "--no-restart", path)
}

// settleSystemUpdate ends a job that waited for the restart. The guard confirms a release at the first login.
// Without one within 15 minutes, or if the release crashes, the unit goes back to the previous one.
func settleSystemUpdate(job *manualUpdateJob) bool {
	if job.Kind != artifactSystem || job.State != "reboot_scheduled" || job.BootID == bootID() {
		return false
	}

	var status struct {
		Running  string `json:"running"`
		Releases []struct {
			Version   string `json:"version"`
			Confirmed bool   `json:"confirmed"`
		} `json:"releases"`
	}
	job.State = "succeeded"
	if err := askSystemTool(&status, "status", "--json"); err != nil {
		job.State, job.Error = "failed", safeUpdateError(err)
	}
	for _, release := range status.Releases {
		if release.Version != job.Version || release.Confirmed {
			continue
		}
		if status.Running == job.Version {
			job.State = "reboot_scheduled"
			return false
		}
		job.State, job.Step = "failed", "reverted"
		job.Error = "version " + job.Version + " did not start, or nobody logged in within 15 minutes; the previous version is running again"
	}

	job.UpdatedAt = time.Now().UTC()
	job.ExpiresAt = job.UpdatedAt.Add(manualUpdateJobLifetime)
	return true
}

func bootID() string {
	content, _ := os.ReadFile(bootIDPath)
	return strings.TrimSpace(string(content))
}

// askSystemTool decodes the one line of JSON that the tool answers.
func askSystemTool(answer any, arguments ...string) error {
	answerErr := errors.New("the update tool gave no answer")
	if err := runSystemTool(func(line string) { answerErr = json.Unmarshal([]byte(line), answer) }, arguments...); err != nil {
		return err
	}
	return answerErr
}

// runSystemTool hands over each line that the tool prints. What it says on stderr is the reason of a failure.
func runSystemTool(handle func(string), arguments ...string) error {
	message := &limitedCommandOutput{limit: 4 << 10}
	cmd := exec.Command(systemTool, arguments...)
	cmd.Stderr = message
	output, err := cmd.StdoutPipe()
	if err != nil {
		return err
	}
	if err := cmd.Start(); err != nil {
		return err
	}
	for lines := bufio.NewScanner(output); lines.Scan(); {
		handle(lines.Text())
	}
	if err := cmd.Wait(); err != nil {
		return errors.New(strings.TrimSpace(message.String()))
	}
	return nil
}
