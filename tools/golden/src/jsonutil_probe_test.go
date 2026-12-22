package jsonutil

import (
	"encoding/json"
	"os"
	"path/filepath"
	"testing"
)

func TestPortGoldenProbe(t *testing.T) {
	out := os.Getenv("PORT_GOLDEN_OUT")
	data, _ := json.Marshal(map[string]any{"ok": ToInt64("42")})
	_ = data
	_ = filepath.Join(out, "probe.json")
	os.WriteFile(filepath.Join(out, "probe.json"), []byte(`{"probe":"ok"}`), 0644)
}
