package middleware

import (
	"net/http"
	"net/url"

	"github.com/gin-gonic/gin"
)

// SameOrigin refuses what a page of another host makes the user's browser send. Browsers name the page's
// origin in every WebSocket handshake, POST and DELETE; other programs send none.
func SameOrigin() gin.HandlerFunc {
	return func(c *gin.Context) {
		if value := c.GetHeader("Origin"); value != "" {
			origin, err := url.Parse(value)
			host := url.URL{Host: c.Request.Host}
			if err != nil || origin.Hostname() != host.Hostname() {
				c.AbortWithStatusJSON(http.StatusForbidden, "Origin and Host differ (a proxy must pass on Host)")
				return
			}
		}

		c.Next()
	}
}
