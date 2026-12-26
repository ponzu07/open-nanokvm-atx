package application

import (
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/gin-gonic/gin"
)

// useSystemTool puts a shell script in place of the command line tool and returns its directory.
func useSystemTool(t *testing.T) string {
	t.Helper()
	prepareUpdateWorkerTest(t)
	tool, boot, reboot := systemTool, bootIDPath, firmwareRebootScheduler
	t.Cleanup(func() { systemTool, bootIDPath, firmwareRebootScheduler = tool, boot, reboot })

	directory := t.TempDir()
	systemTool = filepath.Join(directory, "tool")
	bootIDPath = filepath.Join(directory, "boot_id")
	putFile(t, bootIDPath, "first\n")
	putFile(t, systemTool, `#!/bin/sh
echo "$*" >>"$0.log"
if [ -e "$0.error" ]; then cat "$0.error" >&2; exit 1; fi
case $1 in
inspect) echo '{"version":"1.3.0","expandedBytes":1000}' ;;
update) echo 10; echo 90 ;;
status) cat "$0.status" ;;
esac
`)
	return directory
}

func putFile(t *testing.T, path, content string) {
	t.Helper()
	if err := os.WriteFile(path, []byte(content), 0o700); err != nil {
		t.Fatal(err)
	}
}

func startSystemJob(t *testing.T) manualUpdateJob {
	t.Helper()
	path := filepath.Join(t.TempDir(), "package")
	putFile(t, path, "package")
	inspection, err := inspectSystemPackage(path)
	if err != nil {
		t.Fatal(err)
	}
	job, err := stageOnlineUpdate(path, inspection)
	if err != nil {
		t.Fatal(err)
	}
	return job
}

func TestSystemUpdateIsWrittenThenSavedThenRestarted(t *testing.T) {
	useSystemTool(t)
	job := startSystemJob(t)
	restarted := false
	firmwareRebootScheduler = func(id string) error {
		saved, err := loadManualJob(id)
		if err != nil || saved.State != "reboot_scheduled" || saved.Step != "restart" || saved.BootID != "first" {
			t.Fatalf("restarted before the state was saved: %#v, %v", saved, err)
		}
		restarted = true
		return nil
	}

	if err := runManualUpdateJob(job.ID); err != nil || !restarted {
		t.Fatalf("restarted: %t, %v", restarted, err)
	}
	if _, err := os.Stat(manualArtifactPath(job.ID)); !os.IsNotExist(err) {
		t.Fatalf("the package still takes up space: %v", err)
	}
	log, _ := os.ReadFile(systemTool + ".log")
	if path := manualArtifactPath(job.ID); !strings.HasSuffix(string(log), "\ninspect "+path+"\nupdate --no-restart "+path+"\n") {
		t.Fatalf("calls of the tool: %q", log)
	}
}

func TestSystemUpdateIsRefusedWithTheReasonOfTheTool(t *testing.T) {
	useSystemTool(t)
	job := startSystemJob(t)
	firmwareRebootScheduler = func(string) error { t.Fatal("restarted without an update"); return nil }
	putFile(t, systemTool+".error", "the signature is wrong\n")

	if _, err := inspectSystemPackage("package"); err == nil || err.Error() != "the signature is wrong" {
		t.Fatalf("inspection: %v", err)
	}
	if err := runManualUpdateJob(job.ID); err == nil {
		t.Fatal("installed")
	}
	if saved, err := loadManualJob(job.ID); err != nil || saved.State != "failed" || saved.Error != "the signature is wrong" {
		t.Fatalf("job: %#v, %v", saved, err)
	}

	systemTool = "/missing"
	if _, err := inspectSystemPackage("package"); err == nil || !strings.Contains(err.Error(), "/missing") {
		t.Fatalf("without the tool: %v", err)
	}
}

func TestSystemUpdateIsSettledByTheRecordOfTheRelease(t *testing.T) {
	const (
		trial     = `{"running":"1.3.0","releases":[{"version":"1.2.0","confirmed":true},{"version":"1.3.0","confirmed":false}]}`
		confirmed = `{"running":"1.3.0","releases":[{"version":"1.2.0","confirmed":true},{"version":"1.3.0","confirmed":true}]}`
		wentBack  = `{"running":"1.2.0","releases":[{"version":"1.2.0","confirmed":true},{"version":"1.3.0","confirmed":false}]}`
		back      = `{"running":"1.2.0","releases":[{"version":"1.2.0","confirmed":true},{"version":"1.3.0","confirmed":true}]}`
		later     = `{"running":"1.2.0","releases":[{"version":"1.2.0","confirmed":true},{"version":"1.4.0","confirmed":false}]}`
	)
	for _, test := range []struct{ name, boot, status, state, step string }{
		{"before the restart", "first", wentBack, "reboot_scheduled", "restart"},
		{"nobody has logged in yet", "second", trial, "reboot_scheduled", "restart"},
		{"after a login", "second", confirmed, "succeeded", "restart"},
		{"the previous release is running again", "second", wentBack, "failed", "reverted"},
		{"it worked, and the user went back later", "second", back, "succeeded", "restart"},
		{"a later update has replaced it", "second", later, "succeeded", "restart"},
		{"the tool does not answer", "second", "", "failed", "restart"},
	} {
		t.Run(test.name, func(t *testing.T) {
			useSystemTool(t)
			firmwareRebootScheduler = func(string) error { return nil }
			job := startSystemJob(t)
			if err := runManualUpdateJob(job.ID); err != nil {
				t.Fatal(err)
			}

			putFile(t, bootIDPath, test.boot+"\n")
			putFile(t, systemTool+".status", test.status)
			gin.SetMode(gin.TestMode)
			recorder := httptest.NewRecorder()
			c, _ := gin.CreateTestContext(recorder)
			(&Service{}).GetUpdateStatus(c)
			body := recorder.Body.String()
			if !strings.Contains(body, `"state":"`+test.state+`"`) || !strings.Contains(body, `"step":"`+test.step+`"`) {
				t.Fatal(body)
			}
			if failed := strings.Contains(body, `"error":`); failed != (test.state == "failed") {
				t.Fatalf("reason: %s", body)
			}
		})
	}
}

func TestAnOldResultIsNotShownForever(t *testing.T) {
	useSystemTool(t)
	job := startSystemJob(t)
	job.State, job.ExpiresAt = "failed", time.Now().Add(-time.Second)
	if err := saveManualJob(job); err != nil {
		t.Fatal(err)
	}
	gin.SetMode(gin.TestMode)
	recorder := httptest.NewRecorder()
	c, _ := gin.CreateTestContext(recorder)
	(&Service{}).GetUpdateStatus(c)
	if body := recorder.Body.String(); strings.Contains(body, job.ID) {
		t.Fatal(body)
	}
}
