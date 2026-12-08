package proxy

import (
	"os"
	"path/filepath"
	"proxy429/internal/config"
	"testing"
)

// TestLoadStartupConfigDegradesInsteadOfFailing locks the promise that replaced the old fatal path: a config file the
// strict loader rejects must not stop the process. It returns a runnable config plus the reason, so the console can
// start and the user can fix the file in the browser. Before this, the process exited with the file's parse error and
// the GUI build showed nothing at all.
func TestLoadStartupConfigDegradesInsteadOfFailing(t *testing.T) {
	dir := t.TempDir()

	broken := filepath.Join(dir, "broken.json")
	if err := os.WriteFile(broken, []byte(`{
		"listen": "127.0.0.1:19192",
		"lazyApply": {"totallyUnknownKey": 1}
	}`), 0644); err != nil {
		t.Fatal(err)
	}

	c, warns, degraded := loadStartupConfig(broken)
	if degraded == "" {
		t.Fatal("a rejected file must report a degraded reason")
	}
	if c == nil {
		t.Fatal("a rejected file must still yield a runnable config")
	}
	if c.Listen != "127.0.0.1:19192" {
		t.Errorf("listen = %q, want the salvaged address so the console lands where the user expects", c.Listen)
	}
	if len(warns) != 0 {
		t.Errorf("a rejected file yields no key warnings, got %v", warns)
	}
	if c.Upstream != "" || len(c.Routes) != 0 {
		t.Error("degraded startup must not forward traffic")
	}

	good := filepath.Join(dir, "good.json")
	if err := os.WriteFile(good, []byte(`{"listen": "127.0.0.1:19193", "upstream": "http://u"}`), 0644); err != nil {
		t.Fatal(err)
	}
	c, _, degraded = loadStartupConfig(good)
	if degraded != "" {
		t.Errorf("a loadable file must not degrade: %q", degraded)
	}
	if c.Listen != "127.0.0.1:19193" || c.Upstream != "http://u" {
		t.Errorf("normal load altered: %+v", c)
	}

	// A file that is missing entirely: the path is still reported, and the config still runs the console.
	c, _, degraded = loadStartupConfig(filepath.Join(dir, "absent.json"))
	if degraded == "" || c == nil || c.Listen == "" {
		t.Errorf("missing file must degrade with a usable address: degraded=%q c=%+v", degraded, c)
	}
}

// TestDegradedReloadRecovers locks the recovery path: saving a valid file clears the error flag that drives the red
// banner and the tray, so the console can actually walk the user back to a working proxy.
func TestDegradedReloadRecovers(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "cfg.json")
	if err := os.WriteFile(path, []byte(`{"upstream":"http://u","lazyApply":{"totallyUnknownKey":1}}`), 0644); err != nil {
		t.Fatal(err)
	}
	oldPath := config.CurrentConfigPath()
	oldCfg := config.Current()
	defer func() {
		config.SetCurrentPath(oldPath)
		config.Store(oldCfg)
		config.SetConfigLoadError("")
	}()
	config.SetCurrentPath(path)

	if err := reloadConfig(); err == nil {
		t.Fatal("the broken file must fail to reload")
	}
	if config.ConfigLoadError() == "" {
		t.Error("a failed reload must leave the reason visible")
	}

	if err := os.WriteFile(path, []byte(`{"upstream":"http://u","listen":"127.0.0.1:19194"}`), 0644); err != nil {
		t.Fatal(err)
	}
	if err := reloadConfig(); err != nil {
		t.Fatalf("the fixed file must reload: %v", err)
	}
	if got := config.ConfigLoadError(); got != "" {
		t.Errorf("a successful reload must clear the error, got %q", got)
	}
	if c := config.Current(); c == nil || c.Listen != "127.0.0.1:19194" {
		t.Errorf("fixed config not applied: %+v", c)
	}
}
