package config

import "testing"

// TestSalvageConfigKeepsTheConsoleReachable locks the degraded-startup contract: a file that cannot be loaded must still
// yield a runnable config, because the web console is the only place that fixes it. The reachability fields are
// recovered leniently; nothing else is trusted, and forwarding stays disabled (empty upstream).
func TestSalvageConfigKeepsTheConsoleReachable(t *testing.T) {
	// The unknown key is what makes the strict loader reject this file (lazyApply uses DisallowUnknownFields).
	broken := []byte(`{
		"listen": "127.0.0.1:19190",
		"responses_listen": "127.0.0.1:19191",
		"log_file": "proxy.log",
		"upstream": "http://should-not-be-used.example.com",
		"lazyApply": {"totallyUnknownKey": 1}
	}`)
	if _, _, err := ParseConfig(broken); err == nil {
		t.Fatal("fixture must be a file the strict loader rejects")
	}

	c := SalvageConfig(broken)
	if c.Listen != "127.0.0.1:19190" {
		t.Errorf("listen = %q, want the salvaged address", c.Listen)
	}
	if c.ResponsesListen != "127.0.0.1:19191" {
		t.Errorf("responses_listen = %q, want the salvaged address", c.ResponsesListen)
	}
	if c.LogFile != "proxy.log" {
		t.Errorf("log_file = %q, want the salvaged path (diagnosis needs it)", c.LogFile)
	}
	// Forwarding must stay off: an unverified upstream could send the user's traffic somewhere unintended.
	if c.Upstream != "" || len(c.Routes) != 0 {
		t.Errorf("degraded config must not forward: upstream=%q routes=%v", c.Upstream, c.Routes)
	}
	if c.UpstreamHeaderTimeoutSec <= 0 || c.PingIntervalSec <= 0 || c.RecentSampleWindow <= 0 {
		t.Errorf("defaults missing: %+v", c)
	}
}

// TestSalvageConfigFallsBackToATemplateAddress pins the cases where nothing can be read: the console still gets an
// address (the shipped template's), never an empty one — an empty listen would bind port 80.
func TestSalvageConfigFallsBackToATemplateAddress(t *testing.T) {
	for name, data := range map[string][]byte{
		"nil":          nil,
		"not json":     []byte("{{{ not json"),
		"wrong type":   []byte(`{"listen": 42}`),
		"blank listen": []byte(`{"listen": "   "}`),
	} {
		c := SalvageConfig(data)
		if c.Listen != defaultDegradedListen {
			t.Errorf("%s: listen = %q, want %q", name, c.Listen, defaultDegradedListen)
		}
	}
}

// TestConfigLoadErrorRoundTrip locks the flag the tray and the Status banner read.
func TestConfigLoadErrorRoundTrip(t *testing.T) {
	SetConfigLoadError("boom")
	if got := ConfigLoadError(); got != "boom" {
		t.Errorf("ConfigLoadError() = %q", got)
	}
	SetConfigLoadError("")
	if got := ConfigLoadError(); got != "" {
		t.Errorf("clearing failed: %q", got)
	}
}
