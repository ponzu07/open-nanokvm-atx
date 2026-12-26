package vm

import (
	"fmt"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/gin-gonic/gin"
)

func TestSetGpioRefusesAnEndlessPress(t *testing.T) {
	gin.SetMode(gin.TestMode)
	for duration, want := range map[int]string{
		maxPressTime:     `"code":-3`, // taken, but there is no such line here
		maxPressTime + 1: `"code":-1`,
	} {
		recorder := httptest.NewRecorder()
		c, _ := gin.CreateTestContext(recorder)
		c.Request = httptest.NewRequest("POST", "/", strings.NewReader(fmt.Sprintf(`{"type": "power", "duration": %d}`, duration)))
		c.Request.Header.Set("Content-Type", "application/json")
		(&Service{}).SetGpio(c)
		if body := recorder.Body.String(); !strings.Contains(body, want) {
			t.Errorf("%d ms: %s", duration, body)
		}
	}
}
