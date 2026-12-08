package proxy

import (
	"net/http"
	"os"
	"path/filepath"
	"proxy429/internal/config"
	"strings"
	"testing"
)

// TestSearchGuardFromLegacyConfigFile closes the gap that shipped a broken release: the guard was renamed, and every
// config already on disk still spelled the option the old way inside lazyApply — the one object decoded with
// DisallowUnknownFields — so the process aborted before its tray existed and the app simply never opened. The unit
// tests all built Config structs in Go and never loaded a real file, so nothing caught it.
//
// This drives the whole chain the user actually walks: a legacy-spelled config file on disk -> LoadConfig ->
// the real handler -> the guard firing on an empty search.
func TestSearchGuardFromLegacyConfigFile(t *testing.T) {
	const legacyCfg = `{
		"upstream": "http://no-default.example.com",
		"listen": "127.0.0.1:18080",
		"max_retries": 0,
		"total_budget_sec": 10,
		"lazyApply": {"noBullshitOnEmptyClaudeSearch": true},
		"routes": [{"pattern": "claude-opus*", "url": "http://route.example.com", "api": "sk", "model": "kimi-for-coding"}]
	}`
	p := filepath.Join(t.TempDir(), "legacy.json")
	if err := os.WriteFile(p, []byte(legacyCfg), 0644); err != nil {
		t.Fatal(err)
	}
	c, warns, err := config.LoadConfig(p)
	if err != nil {
		t.Fatalf("a legacy-spelled config must still load (this is what made the app unopenable): %v", err)
	}
	if len(warns) != 1 {
		t.Errorf("expected one migration warning, got %v", warns)
	}

	got := runSearchGuardE2E(t, c.Routes[0], nil, true, searchSubagentReq,
		http.StatusOK, "text/event-stream", searchGuardUpstreamSSE(`[]`, searchGuardFabricatedAnswer), c.LazyApply)

	if !strings.Contains(got.client, searchGuardFixedText) {
		t.Errorf("the legacy-spelled option must still arm the guard: %s", got.client)
	}
	if strings.Contains(got.client, searchGuardFabricatedAnswer) {
		t.Errorf("fabricated answer leaked: %s", got.client)
	}
	if !got.flight.SearchGuard {
		t.Error("flight should carry the empty-search badge")
	}
}
