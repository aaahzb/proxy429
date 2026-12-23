package translate

import (
	"net/http"
	"os"
)

type httpHeader = http.Header

func tSkipGoldenEnv() bool {
	return os.Getenv("PORT_GOLDEN_OUT") == ""
}
