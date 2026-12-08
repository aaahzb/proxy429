package config

import (
	"strings"
	"testing"
)

// TestLegacyGuardKeyStillLoads locks the rename's backward compatibility. The option was renamed from
// noBullshitOnEmptyClaudeSearch to noBullshitOnEmptyStandaloneSearch; configs already on disk keep the old
// spelling, and every one of them sits inside lazyApply — the one object decoded with DisallowUnknownFields.
// An unaliased old key therefore aborted startup with "json: unknown field", and the GUI-subsystem build has
// no console, so the app simply never opened. The old spelling must load, keep working, and warn.
func TestLegacyGuardKeyStillLoads(t *testing.T) {
	const body = `{
		"upstream": "http://u",
		"lazyApply": {"noBullshitOnEmptyClaudeSearch": true},
		"routes": [{"pattern": "claude-opus*", "url": "http://a", "noBullshitOnEmptyClaudeSearch": true}],
		"search_fallback": {"url": "http://s", "noBullshitOnEmptyClaudeSearch": true}
	}`
	c, warns, err := ParseConfig([]byte(body))
	if err != nil {
		t.Fatalf("legacy key must not fail the load: %v", err)
	}
	if len(c.Routes) != 1 || c.SearchFallback == nil {
		t.Fatalf("config did not decode: %+v", c)
	}
	// The point of a rename is the behavior, not just a clean load: the option must still be in effect.
	if la := c.LazyApply; la == nil || la.NoBullshitOnEmptyStandaloneSearch == nil || !*la.NoBullshitOnEmptyStandaloneSearch {
		t.Errorf("lazyApply legacy key did not take effect: %+v", c.LazyApply)
	}
	if !EffectiveSearchGuard(c, &c.Routes[0], nil) {
		t.Error("route legacy key did not take effect")
	}
	if c.SearchFallback.NoBullshitOnEmptyStandaloneSearch == nil || !*c.SearchFallback.NoBullshitOnEmptyStandaloneSearch {
		t.Errorf("search_fallback legacy key did not take effect: %+v", c.SearchFallback)
	}
	// One warning per renamed key occurrence, naming the old spelling so the operator can migrate.
	if len(warns) != 3 {
		t.Errorf("warnings = %v, want one per renamed occurrence", warns)
	}
	for _, w := range warns {
		if w != "noBullshitOnEmptyClaudeSearch" {
			t.Errorf("unexpected warning key %q", w)
		}
	}
	if msg := ConfigKeyNoticeEN("noBullshitOnEmptyClaudeSearch"); !strings.Contains(msg, "noBullshitOnEmptyStandaloneSearch") {
		t.Errorf("notice should name the new spelling: %s", msg)
	}
}

// TestLegacyGuardKeyExplicitFalse pins the tri-state contract across the alias: an old-spelling explicit false must
// still beat a fallback true, exactly like the new spelling does.
func TestLegacyGuardKeyExplicitFalse(t *testing.T) {
	const body = `{
		"upstream": "http://u",
		"routes": [{"pattern": "a", "url": "http://a", "noBullshitOnEmptyClaudeSearch": false}],
		"search_fallback": {"url": "http://s", "noBullshitOnEmptyClaudeSearch": true}
	}`
	c, _, err := ParseConfig([]byte(body))
	if err != nil {
		t.Fatalf("load: %v", err)
	}
	if EffectiveSearchGuard(c, &c.Routes[0], c.SearchFallback) {
		t.Error("legacy explicit false must beat a fallback true")
	}
}

// TestLegacyAndCurrentKeyTogether keeps the current spelling authoritative when a half-migrated file carries both.
func TestLegacyAndCurrentKeyTogether(t *testing.T) {
	const body = `{
		"upstream": "http://u",
		"routes": [{"pattern": "a", "url": "http://a",
			"noBullshitOnEmptyClaudeSearch": true,
			"noBullshitOnEmptyStandaloneSearch": false}]
	}`
	c, _, err := ParseConfig([]byte(body))
	if err != nil {
		t.Fatalf("load: %v", err)
	}
	if EffectiveSearchGuard(c, &c.Routes[0], nil) {
		t.Error("the current spelling must win over the legacy one")
	}
}

// TestLegacyKeyInStringValueUntouched makes sure the alias rewrites JSON keys only: a string value mentioning the
// option name stays byte-identical.
func TestLegacyKeyInStringValueUntouched(t *testing.T) {
	const body = `{"upstream":"http://u","note":"noBullshitOnEmptyClaudeSearch":true}`
	if _, _, err := ParseConfig([]byte(body)); err == nil {
		t.Fatal("a string value that merely looks like a key must not repair the JSON")
	}
	out, renamed := renameLegacyConfigKeys([]byte(body))
	if len(renamed) != 0 || string(out) != body {
		t.Errorf("rewrote a value instead of a key: %q", out)
	}
}
