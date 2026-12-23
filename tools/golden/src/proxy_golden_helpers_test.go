package proxy

import (
	"encoding/hex"
	"io"
	"net/http"
	"net/http/httptest"
	"strconv"
	"strings"
)

func ioReadAll(r io.Reader) ([]byte, error) { return io.ReadAll(r) }

func httptestNewRequest(method, target string, body io.Reader) *http.Request {
	return httptest.NewRequest(method, target, body)
}

func itoa(i int) string { return strconv.Itoa(i) }

func hexPrefix(b []byte, n int) string {
	if len(b) < n {
		n = len(b)
	}
	return strings.ToUpper(hex.EncodeToString(b[:n]))
}
