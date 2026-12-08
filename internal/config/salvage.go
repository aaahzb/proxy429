package config

import (
	"encoding/json"
	"strings"
	"sync/atomic"
)

// defaultDegradedListen is the console address used when the config file cannot be read well enough to name one.
// It matches the shipped template, so a broken file still leaves the console where the user expects it.
const defaultDegradedListen = "127.0.0.1:8080"

// configLoadError holds why the running instance is not using its config file ("" = the file loaded fine). A
// non-empty value means the proxy runs on SalvageConfig's defaults: console-only, forwarding nothing. It travels to
// the Status tab and the tray so the reason is visible before the user starts editing.
var configLoadError atomic.Value // string

// SetConfigLoadError records (or clears, with "") the reason the config file is not in effect.
func SetConfigLoadError(msg string) { configLoadError.Store(msg) }

// ConfigLoadError returns the recorded reason, or "" when the config loaded fine.
func ConfigLoadError() string {
	v, _ := configLoadError.Load().(string)
	return v
}

// SalvageConfig builds the most usable config it can from bytes that failed to load, so a broken file cannot lock the
// user out of the console that fixes it. Only the fields needed to reach that console are recovered (listen address,
// Responses listener, log file); everything else takes safe defaults, and nothing is forwarded — the upstream stays
// empty, so requests get an honest 502 until the file is fixed. Unparsable bytes simply mean "defaults everywhere".
func SalvageConfig(data []byte) *Config {
	c := &Config{
		Listen:                   defaultDegradedListen,
		TotalBudgetSec:           10,
		UpstreamHeaderTimeoutSec: 70,
		PingIntervalSec:          5,
		RecentSampleWindow:       20,
	}
	var top map[string]json.RawMessage
	if len(data) == 0 || json.Unmarshal(data, &top) != nil {
		return c
	}
	// Top-level keys are matched the same case-insensitive way the real loader matches them, and a value of the wrong
	// type is ignored rather than fatal: the point here is to keep going.
	str := func(key string) string {
		_, raw, ok := findTopKey(top, key)
		if !ok {
			return ""
		}
		var s string
		if json.Unmarshal(raw, &s) != nil {
			return ""
		}
		return strings.TrimSpace(s)
	}
	if v := str("listen"); v != "" {
		c.Listen = v
	}
	c.ResponsesListen = str("responses_listen")
	c.LogFile = str("log_file")
	return c
}
