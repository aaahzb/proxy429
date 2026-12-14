package logview

// End-to-end lock for the scripts served by /__groksetup.*, executed against a temp GROK_HOME
// with seeded configs: the address-only install ([endpoints] xai_api_base_url, [features]
// remote_fetch = false, no default model name), the deletion of any [endpoints] models_base_url
// (earlier script versions wrote one; its presence empties Grok's built-in model catalog), the
// one-time cleanup of model entries written by earlier script versions (restoring [models] values
// from the pre-install backup), the shared window settings ([session]
// auto_compact_threshold_percent plus a [model."<id>"] context_window per enumerated built-in
// model; enumeration comes from a planted `grok models` stub, so the test never depends on the
// machine's installed Grok), and every [compaction.pruning] path — append, in-place rewrite, key
// insertion (mid-file and at EOF), option-off no-op, multi-line string/array content that must
// survive untouched, whitespace-variant table headers, and the implicit-definition conflict
// skips (bare, no-space, and quoted inline-table forms). Every output config.toml is parsed by
// Python's tomllib when available, so "never invalid TOML" is asserted, not just substring counts.

import (
	"context"
	"fmt"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
	"testing"
	"time"
)

type grokScriptVariant struct {
	name     string
	endpoint string
	file     string
	tpl      []byte
	anchors  [5]string
	ps1      bool
}

var grokScriptVariants = []grokScriptVariant{
	{"ps1", "/__groksetup.ps1", "grok-setup.ps1", grokSetupPS1, grokPS1Anchors, true},
	{"sh", "/__groksetup.sh", "grok-setup.sh", grokSetupSH, grokSHAnchors, false},
}

type grokScriptCase struct {
	name  string
	query string
	// queries, when non-empty, bakes a different script per run (run i uses queries[min(i, last)]);
	// query is then unused. For transitions between two console states (cache on -> off).
	queries []string
	seed    map[string]string // files written into GROK_HOME before the first run (subdirs are created)
	runs    int               // sequential runs; 0 = 1
	// ctxWin / compact override the baked window values the case's query carries; 0 = 500000 / 95.
	ctxWin  int
	compact int
	// stubFails plants a `grok models` stub that exits non-zero (the enumeration-failure path).
	stubFails bool
	// want maps a substring to its exact count in the final config.toml.
	want      map[string]int
	forbidden []string // substrings that must not appear in the final config.toml
	wantOut   []string // substrings that must appear in the combined output of all runs
	// wantManifest, when non-empty, is compared verbatim against backup-proxy429/manifest.txt.
	wantManifest string
}

// TestGrokScriptCacheFriendlyMerge runs the baked scripts to prove the cache-friendly edit
// ([compaction.pruning] retained) only does what it should: append the table when absent
// (idempotent on re-run), rewrite the key in place, insert a missing key into an existing table,
// and skip only the conflicting edit (with a warning, exit 0) when the config defines the table
// implicitly and an explicit table would be invalid TOML. cache=0 is the explicit off switch: it
// removes only the value this script writes and drops the table when nothing else is left in it;
// a link baked by an older console carries no cache parameter and still leaves the table alone.
func TestGrokScriptCacheFriendlyMerge(t *testing.T) {
	const q = "?base=http://127.0.0.1:8081/v1"
	cacheQ, plainQ := q+"&cache=1", q
	offQ := q + "&cache=0"
	cases := []grokScriptCase{
		{
			// Address-only install into a brand-new GROK_HOME: only xai_api_base_url and
			// remote_fetch = false appear (a models_base_url would empty the model picker),
			// the manifest's managed set is empty.
			name:  "fresh-install-addresses-only",
			query: plainQ,
			want: map[string]int{
				"[endpoints]": 1,
				`xai_api_base_url = "http://127.0.0.1:8081/v1"`: 1,
				"[features]":           1,
				"remote_fetch = false": 1,
			},
			forbidden:    []string{"[models]", "reasoning_efforts", "models_base_url", `model = "`},
			wantManifest: "original_config_existed=0\nmanaged_models=\n",
		},
		{
			// A v1 config (model entries + [models] default/web_search pointing at them,
			// per the old manifest) migrates to the address-only shape: managed sections
			// and values disappear, a value the pre-install backup also had comes back,
			// user content under the same prefixes survives.
			name:  "v1-migration-cleanup",
			query: plainQ,
			seed: map[string]string{
				"config.toml":                  "[endpoints]\nmodels_base_url = \"http://127.0.0.1:8081/v1\"\n\n[models]\ndefault = \"fable\"\ndefault_reasoning_effort = \"high\"\nweb_search = \"fable-search\"\n\n[model.fable]\nmodel = \"fable\"\nname = \"fable\"\napi_backend = \"responses\"\nreasoning_efforts = [\"low\", \"high\"]\n\n[model.fable-search]\nmodel = \"fable-search\"\nsupports_backend_search = true\n\n[model.\"grok-4.6\"]\nmodel = \"fable\"\n\n[model.grok-4.6]\ntemperature = 0.3\n",
				"backup-proxy429/config.toml":  "[models]\ndefault = \"grok-4.6\"\n",
				"backup-proxy429/manifest.txt": "original_config_existed=1\nmanaged_models=fable,fable-search,grok-4.6\n",
			},
			want: map[string]int{
				"[models]":                          1,
				`default = "grok-4.6"`:              1, // restored from the pre-install backup
				"web_search":                        0, // gone and the backup had none
				`default_reasoning_effort = "high"`: 1, // not a model name: kept
				"[model.fable]":                     0,
				"[model.fable-search]":              0,
				// The managed quoted override and the newly appended window table share the header:
				// the old one is removed and the window table re-appended in listing order.
				"[model.\"grok-4.6\"]":                          1,
				"[model.grok-4.6]":                              1, // user content (nested table, not the literal managed key)
				"temperature = 0.3":                             1,
				"models_base_url":                               0, // the old script's key is deleted
				`xai_api_base_url = "http://127.0.0.1:8081/v1"`: 1,
				"remote_fetch = false":                          1,
			},
			forbidden: []string{"fable-search", "supports_backend_search"},
			wantOut: []string{
				"Removed old [model.fable] (written by an earlier proxy429 setup)",
				"Removed old [model.fable-search] (written by an earlier proxy429 setup)",
				"Removed old [model.grok-4.6] (written by an earlier proxy429 setup)", // the quoted form, reported with quotes stripped
				"Removed endpoints.models_base_url",
				"Removed models.web_search",
				"Restored models.default from the pre-install backup",
			},
			wantManifest: "original_config_existed=1\nmanaged_models=\n",
		},
		{
			// A pre-install backup value that spans multiple lines must never be written back
			// truncated (that would leave invalid TOML): the managed key is removed instead,
			// while a sibling one-line backup value still restores.
			name:  "multiline-backup-value-not-restored",
			query: plainQ,
			seed: map[string]string{
				"config.toml":                  "[endpoints]\nmodels_base_url = \"http://old:9/v1\"\n\n[models]\ndefault = \"fable\"\nweb_search = \"fable-search\"\n",
				"backup-proxy429/config.toml":  "[models]\ndefault = [\n  \"grok-4.6\",\n]\nweb_search = \"grok-4.6\"\n",
				"backup-proxy429/manifest.txt": "original_config_existed=1\nmanaged_models=fable,fable-search\n",
			},
			want: map[string]int{
				"default = ":              0, // multi-line backup value: removed, never written back truncated
				`web_search = "grok-4.6"`: 1, // one-line backup value still restores
				"models_base_url":         0,
			},
			wantOut: []string{
				"Removed models.default",
				"Restored models.web_search from the pre-install backup",
			},
			wantManifest: "original_config_existed=1\nmanaged_models=\n",
		},
		{
			// Re-running after the migration must not touch content the user adds under
			// a name the old manifest used to manage (the v2 manifest's set is empty).
			name:  "v1-migration-rerun-keeps-user-content",
			query: plainQ,
			runs:  2,
			seed: map[string]string{
				"config.toml":                  "[models]\ndefault = \"fable\"\n\n[model.fable]\nmodel = \"fable\"\n",
				"backup-proxy429/manifest.txt": "original_config_existed=1\nmanaged_models=fable\n",
			},
			want: map[string]int{
				"[model.fable]": 0, // removed on the first run (manifest id), not re-created
				"web_search":    0,
			},
			wantManifest: "original_config_existed=0\nmanaged_models=\n",
		},
		{
			// Existing [endpoints]/[features] tables: the old script's models_base_url
			// is deleted (it would empty the model picker), xai_api_base_url and
			// remote_fetch are rewritten in place, sibling keys survive.
			name:  "rewrite-existing-endpoints-and-features",
			query: plainQ,
			seed: map[string]string{
				"config.toml": "[endpoints]\nmodels_base_url = \"http://old:9/v1\"\nxai_api_base_url = \"https://api.x.ai/v1\"\ntimeout_ms = 5000\n\n[features]\nremote_fetch = true\ntelemetry = false\n",
			},
			want: map[string]int{
				"models_base_url":  0,
				"xai_api_base_url": 1,
				`xai_api_base_url = "http://127.0.0.1:8081/v1"`: 1,
				"timeout_ms = 5000":                             1,
				"telemetry = false":                             1,
				"remote_fetch = false":                          1,
			},
			forbidden: []string{"http://old:9/v1", "api.x.ai", "remote_fetch = true"},
			wantOut: []string{
				"Removed endpoints.models_base_url",
				"Rewrote endpoints.xai_api_base_url",
				"Rewrote features.remote_fetch",
			},
		},
		{
			name:  "append-then-idempotent",
			query: cacheQ,
			runs:  2,
			want: map[string]int{
				"[compaction.pruning]":       1,
				`retained = "after_request"`: 1,
			},
			wantOut: []string{
				`Added [compaction.pruning] retained = "after_request"`,
				"Kept compaction.pruning.retained", // second run finds the key and keeps it
			},
		},
		{
			name:  "rewrite-existing-retained",
			query: cacheQ,
			seed:  map[string]string{"config.toml": "[compaction]\nkeep_last_n_turns = 5\n\n[compaction.pruning]\nenabled = true\nkeep_last_n_turns = 3\nretained = \"every_prompt\"\n\n[models]\ndefault = \"old\"\n"},
			want: map[string]int{
				"[compaction.pruning]":       1,
				`retained = "after_request"`: 1,
				"enabled = true":             1,
				"keep_last_n_turns = 3":      1,
				"keep_last_n_turns = 5":      1,
			},
			forbidden: []string{`"every_prompt"`},
			wantOut:   []string{"Rewrote compaction.pruning.retained"},
		},
		{
			name:  "insert-key-into-existing-table",
			query: cacheQ,
			seed:  map[string]string{"config.toml": "[compaction.pruning]\nenabled = true\n\n[models]\ndefault = \"old\"\n"},
			want: map[string]int{
				"[compaction.pruning]":       1,
				`retained = "after_request"`: 1,
				"enabled = true":             1,
			},
			wantOut: []string{`Added retained = "after_request" to existing [compaction.pruning]`},
		},
		{
			name:  "insert-key-at-eof",
			query: cacheQ,
			seed:  map[string]string{"config.toml": "[models]\ndefault = \"old\"\n\n[compaction.pruning]\nenabled = true\n"},
			want: map[string]int{
				"[compaction.pruning]":       1,
				`retained = "after_request"`: 1,
			},
			wantOut: []string{`Added retained = "after_request" to existing [compaction.pruning]`},
		},
		{
			name:  "option-off-leaves-table-alone",
			query: plainQ,
			seed:  map[string]string{"config.toml": "[compaction.pruning]\nretained = \"every_prompt\"\n"},
			want: map[string]int{
				"[compaction.pruning]":      1,
				`retained = "every_prompt"`: 1,
			},
			forbidden: []string{"after_request"},
		},
		{
			name:  "conflict-top-level-dotted-key",
			query: cacheQ,
			seed:  map[string]string{"config.toml": "compaction.pruning.retained = \"every_prompt\"\n"},
			want: map[string]int{
				`compaction.pruning.retained = "every_prompt"`: 1,
				"[endpoints]": 1, // the rest of the install still ran
			},
			forbidden: []string{"[compaction.pruning]", "after_request"},
			wantOut:   []string{"Cache-friendly edit skipped"},
		},
		{
			name:  "conflict-inline-pruning-in-compaction",
			query: cacheQ,
			seed:  map[string]string{"config.toml": "[compaction]\npruning = { retained = \"every_prompt\" }\n"},
			want: map[string]int{
				`pruning = { retained = "every_prompt" }`: 1,
			},
			forbidden: []string{"[compaction.pruning]", "after_request"},
			wantOut:   []string{"Cache-friendly edit skipped"},
		},
		{
			name:  "rewrite-quoted-retained",
			query: cacheQ,
			seed:  map[string]string{"config.toml": "[compaction.pruning]\n\"retained\" = \"every_prompt\"\n"},
			want: map[string]int{
				"[compaction.pruning]":       1,
				`retained = "after_request"`: 1,
			},
			forbidden: []string{`"every_prompt"`, `"retained"`},
			wantOut:   []string{"Rewrote compaction.pruning.retained"},
		},
		{
			name:  "multiline-content-not-rewritten",
			query: cacheQ,
			seed:  map[string]string{"config.toml": "[compaction.pruning]\nnote = \"\"\"\nretained = \"keep-me\"\n\"\"\"\ntags = [\n  \"retained = keep-me\",\n]\n"},
			want: map[string]int{
				"[compaction.pruning]":       1,
				`retained = "keep-me"`:       1, // inside the multi-line string, untouched
				`retained = "after_request"`: 1, // the real key, added because the table has none
				`"""`:                        2,
				`"retained = keep-me",`:      1,
			},
			wantOut: []string{`Added retained = "after_request" to existing [compaction.pruning]`},
		},
		{
			// A "default = ..." line inside a multi-line string is content, not a key:
			// the scanner must not treat it as the [models] default and, with the
			// address-only install, must not write any model name at all.
			name:  "models-multiline-content-not-rewritten",
			query: cacheQ,
			seed:  map[string]string{"config.toml": "[models]\nnickname = \"\"\"\ndefault = \"inner\"\n\"\"\"\n"},
			want: map[string]int{
				`default = "inner"`:          1, // inside the multi-line string, untouched
				`"""`:                        2,
				"[compaction.pruning]":       1, // the cache-friendly append still ran
				`retained = "after_request"`: 1,
			},
			forbidden: []string{`model = "`, `default = "fable"`},
		},
		{
			// `grok models` missing/failing must not abort the install: the address, the feature
			// switch and the session-wide threshold are still written; only the per-model
			// context_window writes are skipped, with an explicit warning.
			name:      "enumeration-failure-skips-model-windows",
			query:     plainQ,
			stubFails: true,
			want: map[string]int{
				"[endpoints]":                         1,
				"[session]":                           1,
				"auto_compact_threshold_percent = 95": 1,
			},
			forbidden: []string{`[model."`, "context_window"},
			wantOut:   []string{"Could not list Grok's built-in models", "per-model context_window writes are skipped"},
		},
		{
			// The shared console row's values are baked into both the session threshold and every
			// per-model window: ctx=131072, compact=90.
			name:    "baked-window-values",
			query:   q + "&ctx=131072&compact=90",
			ctxWin:  131072,
			compact: 90,
		},
		{
			name:  "conflict-inline-no-space",
			query: cacheQ,
			seed:  map[string]string{"config.toml": "[compaction]\npruning={retained=\"every_prompt\"}\n"},
			want: map[string]int{
				`pruning={retained="every_prompt"}`: 1,
			},
			forbidden: []string{"[compaction.pruning]", "after_request"},
			wantOut:   []string{"Cache-friendly edit skipped"},
		},
		{
			name:  "conflict-quoted-pruning-in-compaction",
			query: cacheQ,
			seed:  map[string]string{"config.toml": "[compaction]\n\"pruning\" = { retained = \"every_prompt\" }\n"},
			want: map[string]int{
				`"pruning" = { retained = "every_prompt" }`: 1,
			},
			forbidden: []string{"[compaction.pruning]", "after_request"},
			wantOut:   []string{"Cache-friendly edit skipped"},
		},
		{
			name:  "conflict-top-level-quoted-inline",
			query: cacheQ,
			seed:  map[string]string{"config.toml": "\"compaction\" = { pruning = { retained = \"every_prompt\" } }\n"},
			want: map[string]int{
				`"compaction" = { pruning = { retained = "every_prompt" } }`: 1,
			},
			forbidden: []string{"[compaction.pruning]", "after_request"},
			wantOut:   []string{"Cache-friendly edit skipped"},
		},
		{
			// Sibling keys under the same implicit parent are not a definition of
			// compaction.pruning itself, so the append must proceed (tomllib-valid).
			name:  "sibling-dotted-key-still-appends",
			query: cacheQ,
			seed:  map[string]string{"config.toml": "compaction.keep_last_n_turns = 5\n"},
			want: map[string]int{
				"compaction.keep_last_n_turns = 5": 1,
				"[compaction.pruning]":             1,
				`retained = "after_request"`:       1,
			},
		},
		{
			// TOML allows whitespace around the dots in a table header: the existing
			// [compaction . pruning] table must be recognized and edited in place,
			// not duplicated with a second [compaction.pruning] header.
			name:  "existing-spaced-header",
			query: cacheQ,
			seed:  map[string]string{"config.toml": "[compaction . pruning]\nretained = \"every_prompt\"\n"},
			want: map[string]int{
				"[compaction . pruning]":     1,
				"[compaction.pruning]":       0,
				`retained = "after_request"`: 1,
			},
			forbidden: []string{`"every_prompt"`},
			wantOut:   []string{"Rewrote compaction.pruning.retained"},
		},
		{
			// The console always bakes cache=1 or cache=0: unchecking must undo the edit a checked run
			// made. Nothing else lives in the table, so it disappears entirely and the sections around
			// it keep their blank separators (no blank-line pile-up, no fused tables).
			name:    "cache-off-removes-table",
			queries: []string{cacheQ, offQ},
			seed:    map[string]string{"config.toml": "[features]\nremote_fetch = false\n"},
			want: map[string]int{
				"[compaction.pruning]":       0,
				`retained = "after_request"`: 0,
				"remote_fetch = false":       1,
			},
			forbidden: []string{"after_request"},
			wantOut:   []string{"Removed [compaction.pruning] (cache-friendly off"},
		},
		{
			// The switch is repeatable in both directions: off -> on -> off ends in the same shape.
			name:    "cache-off-on-off-round-trip",
			queries: []string{offQ, cacheQ, offQ},
			seed:    map[string]string{"config.toml": "[features]\nremote_fetch = false\n"},
			want: map[string]int{
				"[compaction.pruning]":       0,
				`retained = "after_request"`: 0,
			},
			forbidden: []string{"after_request"},
			wantOut:   []string{"Removed [compaction.pruning] (cache-friendly off", "Added [compaction.pruning] retained"},
		},
		{
			// Only the value this script writes is removed: the table stays for its other keys.
			name:    "cache-off-keeps-sibling-keys",
			queries: []string{cacheQ, offQ},
			seed:    map[string]string{"config.toml": "[compaction.pruning]\nenabled = true\n"},
			want: map[string]int{
				"[compaction.pruning]":       1,
				"enabled = true":             1,
				`retained = "after_request"`: 0,
			},
			wantOut: []string{"Removed compaction.pruning.retained (cache-friendly off; other keys kept)"},
		},
		{
			// A value the user set is never touched: cache=0 removes only "after_request".
			name:    "cache-off-leaves-user-value",
			queries: []string{offQ},
			seed:    map[string]string{"config.toml": "[compaction.pruning]\nretained = \"every_prompt\"\n"},
			want: map[string]int{
				"[compaction.pruning]":      1,
				`retained = "every_prompt"`: 1,
			},
			forbidden: []string{"after_request"},
		},
		{
			// A comment owns the table visually; removing the key must not orphan the comment.
			name:    "cache-off-keeps-commented-table",
			queries: []string{cacheQ, offQ},
			seed:    map[string]string{"config.toml": "[compaction.pruning]\n# tuned by hand\n"},
			want: map[string]int{
				"[compaction.pruning]": 1,
				"# tuned by hand":      1,
			},
			forbidden: []string{"after_request"},
		},
		{
			// A link baked by an older console carries no cache parameter at all; that state keeps the
			// old meaning (leave the table untouched) instead of silently deleting the setting.
			name:    "cache-unspecified-leaves-table",
			queries: []string{cacheQ, plainQ},
			want: map[string]int{
				"[compaction.pruning]":       1,
				`retained = "after_request"`: 1,
			},
		},
	}
	for _, v := range grokScriptVariants {
		v := v
		t.Run(v.name, func(t *testing.T) {
			shell, skip := grokShell(t, v.ps1)
			if skip != "" {
				t.Skip(skip)
			}
			for _, c := range cases {
				c := c
				t.Run(c.name, func(t *testing.T) {
					runGrokScriptCase(t, v, shell, c)
				})
			}
		})
	}
}

// grokShell resolves the interpreter for a variant; a non-empty second return means skip the variant.
// On Windows, "bash" often resolves to the System32 WSL launcher, which cannot open the MSYS-style
// /c/... paths this test hands out; a candidate only counts when it sees /c/Windows. Git for
// Windows ships its (bash-based) shell as sh.exe, so "sh" is the fallback there.
func grokShell(t *testing.T, ps1 bool) (string, string) {
	t.Helper()
	if ps1 {
		if runtime.GOOS != "windows" {
			return "", "ps1 变体只在 Windows 上执行（powershell.exe）"
		}
		p, err := exec.LookPath("powershell.exe")
		if err != nil {
			return "", "找不到 powershell.exe，跳过脚本执行测试"
		}
		return p, ""
	}
	for _, name := range []string{"bash", "sh"} {
		p, err := exec.LookPath(name)
		if err != nil {
			continue
		}
		if runtime.GOOS == "windows" && exec.Command(p, "-c", "[ -d /c/Windows ]").Run() != nil {
			continue
		}
		return p, ""
	}
	return "", "找不到认识 /c/... 路径的 bash/sh（MSYS/Cygwin），跳过脚本执行测试"
}

// writeGrokStub plants `grok` stubs (a .bat for PowerShell's Get-Command, an executable script for
// sh's command -v) that print the built-in listing "grok models" prints, or fail, and returns the
// directory in native and MSYS form. The enumeration test never depends on the machine's installed
// Grok Build or its version.
func writeGrokStub(t *testing.T, dir string, fail bool) (string, string) {
	t.Helper()
	stubDir := filepath.Join(dir, "stub")
	if err := os.MkdirAll(stubDir, 0o755); err != nil {
		t.Fatalf("创建 grok stub 目录失败: %v", err)
	}
	bat := "@echo off\r\n"
	sh := "#!/bin/sh\n"
	if fail {
		bat += "exit /b 1\r\n"
		sh += "exit 1\n"
	} else {
		bat += "echo   * grok-4.6 (default)\r\n" +
			"echo   - grok-4.5\r\n" +
			"exit /b 0\r\n"
		sh += "echo '  * grok-4.6 (default)'\n" +
			"echo '  - grok-4.5'\n"
	}
	if err := os.WriteFile(filepath.Join(stubDir, "grok.bat"), []byte(bat), 0o644); err != nil {
		t.Fatalf("写入 grok.bat 失败: %v", err)
	}
	if err := os.WriteFile(filepath.Join(stubDir, "grok"), []byte(sh), 0o755); err != nil {
		t.Fatalf("写入 grok stub 失败: %v", err)
	}
	_ = os.Chmod(filepath.Join(stubDir, "grok"), 0o755)
	return stubDir, msysPath(stubDir)
}

func runGrokScriptCase(t *testing.T, v grokScriptVariant, shell string, c grokScriptCase) {
	t.Helper()
	dir := t.TempDir()
	home := filepath.Join(dir, "grokhome")
	if err := os.MkdirAll(home, 0o755); err != nil {
		t.Fatalf("创建 GROK_HOME 失败: %v", err)
	}
	stubNative, stubMSYS := writeGrokStub(t, dir, c.stubFails)
	for name, content := range c.seed {
		path := filepath.Join(home, name)
		if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
			t.Fatalf("创建种子目录 %s 失败: %v", filepath.Dir(path), err)
		}
		if err := os.WriteFile(path, []byte(content), 0o644); err != nil {
			t.Fatalf("写入种子文件 %s 失败: %v", name, err)
		}
	}
	runs := c.runs
	if runs == 0 {
		runs = 1
		if len(c.queries) > 0 {
			runs = len(c.queries) // one run per baked command, in order
		}
	}
	var allOut strings.Builder
	scriptPath := filepath.Join(dir, v.file)
	for i := 0; i < runs; i++ {
		// Bake through the real handler, exactly like the one-line command the console hands out;
		// a multi-query case re-bakes for every run (on -> off has to fetch the other command).
		query := c.query
		if len(c.queries) > 0 {
			query = c.queries[len(c.queries)-1]
			if i < len(c.queries) {
				query = c.queries[i]
			}
		}
		code, body := serveCodexScript(t, grokScriptHandler(v.tpl, v.anchors, !v.ps1), v.endpoint+query)
		if code != http.StatusOK {
			t.Fatalf("烤制 %s 状态码 = %d（应为 200）", v.file, code)
		}
		if err := os.WriteFile(scriptPath, body, 0o755); err != nil {
			t.Fatalf("写入脚本失败: %v", err)
		}
		allOut.WriteString(execGrokScript(t, shell, scriptPath, home, v.ps1, stubNative, stubMSYS))
	}

	data, err := os.ReadFile(filepath.Join(home, "config.toml"))
	if err != nil {
		t.Fatalf("读取 config.toml 失败: %v\n脚本输出:\n%s", err, allOut.String())
	}
	text := string(data)
	assertValidTOML(t, filepath.Join(home, "config.toml"), text)
	// Universal window-settings contract: the stub lists grok-4.6 + grok-4.5, so every successful
	// install writes one [session] threshold and one context_window per listed model. A case's own
	// want entries win (they may assert 0 for a conflicting/removed form).
	want := map[string]int{}
	if !c.stubFails {
		ctxWin, compact := 500000, 95
		if c.ctxWin != 0 {
			ctxWin = c.ctxWin
		}
		if c.compact != 0 {
			compact = c.compact
		}
		want["[session]"] = 1
		want[fmt.Sprintf("auto_compact_threshold_percent = %d", compact)] = 1
		want[`[model."grok-4.6"]`] = 1
		want[`[model."grok-4.5"]`] = 1
		want[fmt.Sprintf("context_window = %d", ctxWin)] = 2
	}
	for s, n := range c.want {
		want[s] = n
	}
	for s, n := range want {
		if got := strings.Count(text, s); got != n {
			t.Errorf("config.toml 中 %q 出现 %d 次（应为 %d）\nconfig:\n%s", s, got, n, text)
		}
	}
	for _, s := range c.forbidden {
		if strings.Contains(text, s) {
			t.Errorf("config.toml 不应包含 %q\nconfig:\n%s", s, text)
		}
	}
	for _, s := range c.wantOut {
		if !strings.Contains(allOut.String(), s) {
			t.Errorf("脚本输出缺少 %q\n输出:\n%s", s, allOut.String())
		}
	}
	if c.wantManifest != "" {
		mdata, err := os.ReadFile(filepath.Join(home, "backup-proxy429", "manifest.txt"))
		if err != nil {
			t.Fatalf("读取 manifest.txt 失败: %v", err)
		}
		if got := string(mdata); got != c.wantManifest {
			t.Errorf("manifest.txt 内容 = %q（应为 %q；重跑清理依赖它只记录仍被托管的模型 id）", got, c.wantManifest)
		}
	}
}

// assertValidTOML parses the script's output config with Python's tomllib when a Python with
// that module exists (all CI runner images ship one); otherwise it skips silently. The merge
// contract is "never invalid TOML", so this asserts the contract itself, not its symptoms.
func assertValidTOML(t *testing.T, path, text string) {
	t.Helper()
	argv := tomlPython()
	if argv == nil {
		return
	}
	out, err := exec.Command(argv[0], append(argv[1:], path)...).CombinedOutput()
	if err != nil {
		t.Errorf("config.toml 不是合法 TOML（tomllib 拒绝）: %v\n%s\nconfig:\n%s", err, out, text)
	}
}

var (
	tomlPythonOnce sync.Once
	tomlPythonCmd  []string // nil: no Python with tomllib on this box
)

// tomlPython resolves a Python interpreter that can parse TOML, probing once per test run.
// -I isolates it from the working directory and PYTHONPATH (no local module injection).
func tomlPython() []string {
	tomlPythonOnce.Do(func() {
		for _, name := range []string{"python3", "python"} {
			p, err := exec.LookPath(name)
			if err != nil {
				continue
			}
			if exec.Command(p, "-c", "import tomllib").Run() == nil {
				tomlPythonCmd = []string{p, "-I", "-c", "import sys, tomllib; tomllib.load(open(sys.argv[1], 'rb'))"}
				return
			}
		}
	})
	return tomlPythonCmd
}

// execGrokScript runs one script invocation against home and returns its combined output. The
// planted stub dir goes first on PATH so `grok models` is deterministic on every machine.
func execGrokScript(t *testing.T, shell, scriptPath, home string, ps1 bool, stubNative, stubMSYS string) string {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Minute)
	defer cancel()
	homeEnv, arg, pathVal := home, scriptPath, stubNative+";"+os.Getenv("PATH")
	var cmd *exec.Cmd
	if ps1 {
		cmd = exec.CommandContext(ctx, shell, "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", arg)
	} else {
		homeEnv, arg = msysPath(home), msysPath(scriptPath)
		pathVal = stubMSYS + ":/usr/local/bin:/usr/bin:/bin"
		cmd = exec.CommandContext(ctx, shell, arg)
	}
	// XAI_API_KEY stops both variants from persisting the placeholder into the real user
	// environment / shell profile; the dedicated persistence tests unset it against a temp HOME.
	cmd.Env = envWithOverrides("GROK_HOME="+homeEnv, "XAI_API_KEY=proxy429", "PATH="+pathVal)
	cmd.Stdin = strings.NewReader("")
	out, err := cmd.CombinedOutput()
	if err != nil {
		t.Fatalf("脚本执行失败（%s）: %v\n%s", filepath.Base(scriptPath), err, out)
	}
	return string(out)
}

// TestGrokScriptSHXaiApiKeyLifecycle drives the shell variant install -> rerun -> restore against
// a temp HOME with XAI_API_KEY unset: the install writes the marked placeholder block into the
// shell rc file it records in backup-proxy429/xai-api-key-created (through a dotfiles-style
// symlinked rc, so the link survives and the target gets the block), the rerun keeps exactly one
// block, and restore removes it again while unrelated rc lines survive. A key a startup file
// already exports is never overridden, and a block the user edited is left in place by both the
// rerun and the restore (same rule as the ps1 variant's User-scope placeholder).
func TestGrokScriptSHXaiApiKeyLifecycle(t *testing.T) {
	shell, skip := grokShell(t, false)
	if skip != "" {
		t.Skip(skip)
	}
	_, stubMSYS := writeGrokStub(t, t.TempDir(), false)

	rcName := ".bashrc"
	if runtime.GOOS == "darwin" {
		rcName = ".bash_profile"
	}
	blockOpen := "# >>> proxy429 grok build setup >>>"
	const q = "?base=http://127.0.0.1:8081/v1"

	// run executes one baked script against an isolated HOME/GROK_HOME with no XAI_API_KEY.
	run := func(home, grokHome, query, stdin string) string {
		t.Helper()
		code, body := serveCodexScript(t, grokScriptHandler(grokSetupSH, grokSHAnchors, true), "/__groksetup.sh"+query)
		if code != http.StatusOK {
			t.Fatalf("烤制 grok-setup.sh 状态码 = %d（应为 200）", code)
		}
		dir := t.TempDir()
		scriptPath := filepath.Join(dir, "grok-setup-baked.sh")
		if err := os.WriteFile(scriptPath, body, 0o755); err != nil {
			t.Fatalf("写入脚本失败: %v", err)
		}
		ctx, cancel := context.WithTimeout(context.Background(), 2*time.Minute)
		defer cancel()
		cmd := exec.CommandContext(ctx, shell, msysPath(scriptPath))
		cmd.Env = envWithOverrides(
			"HOME="+msysPath(home),
			"GROK_HOME="+msysPath(grokHome),
			"SHELL=/bin/bash",
			"XAI_API_KEY=",
			"PATH="+stubMSYS+":/usr/local/bin:/usr/bin:/bin",
		)
		cmd.Stdin = strings.NewReader(stdin)
		out, err := cmd.CombinedOutput()
		if err != nil {
			t.Fatalf("脚本执行失败: %v\n%s", err, out)
		}
		return string(out)
	}
	newHome := func(t *testing.T) (string, string) {
		t.Helper()
		home := t.TempDir()
		grokHome := filepath.Join(home, "grokhome")
		if err := os.MkdirAll(grokHome, 0o755); err != nil {
			t.Fatalf("创建 GROK_HOME 失败: %v", err)
		}
		return home, grokHome
	}

	// install (through a symlinked rc outside Windows: the block lands in the target, the link survives)
	home, grokHome := newHome(t)
	rcPath := filepath.Join(home, rcName)
	if runtime.GOOS == "windows" {
		// Creating symlinks needs a privilege the CI account does not have; a regular rc is enough here.
		if err := os.WriteFile(rcPath, []byte("# user line\nexport FOO=1\n"), 0o644); err != nil {
			t.Fatalf("写入 seed rc 失败: %v", err)
		}
	} else {
		target := filepath.Join(home, "dotfiles", "shellrc")
		if err := os.MkdirAll(filepath.Dir(target), 0o755); err != nil {
			t.Fatalf("创建 dotfiles 目录失败: %v", err)
		}
		if err := os.WriteFile(target, []byte("# user line\nexport FOO=1\n"), 0o644); err != nil {
			t.Fatalf("写入 rc 目标失败: %v", err)
		}
		if err := os.Symlink(target, rcPath); err != nil {
			t.Fatalf("创建 rc 符号链接失败: %v", err)
		}
	}

	out1 := run(home, grokHome, q, "")
	rc := readFile(t, rcPath)
	if strings.Count(rc, blockOpen) != 1 {
		t.Errorf("安装后 rc 应恰有一个 proxy429 XAI_API_KEY 块（%q 出现 %d 次）:\n%s", blockOpen, strings.Count(rc, blockOpen), rc)
	}
	for _, want := range []string{"# user line", "export FOO=1", "export XAI_API_KEY='proxy429'"} {
		if !strings.Contains(rc, want) {
			t.Errorf("rc 缺少 %q\n%s", want, rc)
		}
	}
	if !strings.Contains(out1, "XAI_API_KEY placeholder written to") {
		t.Errorf("安装输出缺少持久化提示:\n%s", out1)
	}
	if runtime.GOOS != "windows" {
		if fi, err := os.Lstat(rcPath); err != nil || fi.Mode()&os.ModeSymlink == 0 {
			t.Errorf("安装后 rc 的符号链接应保留（err=%v）", err)
		}
	}
	marker := filepath.Join(grokHome, "backup-proxy429", "xai-api-key-created")
	if got, want := readFile(t, marker), "rc_file="+msysPath(home)+"/"+rcName+"\n"; got != want {
		t.Errorf("xai-api-key-created = %q（应为 %q）", got, want)
	}

	// rerun: still exactly one block
	run(home, grokHome, q, "")
	if rc = readFile(t, rcPath); strings.Count(rc, blockOpen) != 1 {
		t.Errorf("重跑后 rc 仍应恰有一个块:\n%s", rc)
	}

	// restore: the block disappears, the user's own lines stay, the marker/backup dir go away
	run(home, grokHome, "?action=restore", "y\n")
	rc = readFile(t, rcPath)
	if strings.Contains(rc, blockOpen) || strings.Contains(rc, "XAI_API_KEY") {
		t.Errorf("restore 后 rc 仍含 proxy429 块:\n%s", rc)
	}
	if !strings.Contains(rc, "# user line") || !strings.Contains(rc, "export FOO=1") {
		t.Errorf("restore 丢弃了用户的 rc 内容:\n%s", rc)
	}
	if _, err := os.Stat(filepath.Join(grokHome, "backup-proxy429")); !os.IsNotExist(err) {
		t.Errorf("restore 应删除备份目录")
	}

	// a key a startup file already exports is never overridden
	home2, grokHome2 := newHome(t)
	rc2 := filepath.Join(home2, rcName)
	if err := os.WriteFile(rc2, []byte("export XAI_API_KEY='sk-real'\n"), 0o644); err != nil {
		t.Fatalf("写入 seed rc 失败: %v", err)
	}
	out2 := run(home2, grokHome2, q, "")
	if strings.Contains(readFile(t, rc2), blockOpen) {
		t.Errorf("rc 已导出 XAI_API_KEY 时不应再追加代理块:\n%s", readFile(t, rc2))
	}
	if !strings.Contains(out2, "already exported by") {
		t.Errorf("安装输出应说明沿用已有的 XAI_API_KEY:\n%s", out2)
	}

	// a block the user edited is left in place by the rerun and by restore
	home3, grokHome3 := newHome(t)
	rc3Path := filepath.Join(home3, rcName)
	run(home3, grokHome3, q, "")
	edited := strings.Replace(readFile(t, rc3Path), "export XAI_API_KEY='proxy429'", "export XAI_API_KEY='sk-user'", 1)
	if err := os.WriteFile(rc3Path, []byte(edited), 0o644); err != nil {
		t.Fatalf("改写 rc 失败: %v", err)
	}
	out3 := run(home3, grokHome3, q, "")
	if !strings.Contains(out3, "edited since installation") {
		t.Errorf("重跑应提示块已被编辑:\n%s", out3)
	}
	run(home3, grokHome3, "?action=restore", "y\n")
	rc3 := readFile(t, rc3Path)
	if !strings.Contains(rc3, blockOpen) || !strings.Contains(rc3, "sk-user") {
		t.Errorf("restore 不应删除用户编辑过的块:\n%s", rc3)
	}
}

// msysPath converts a native Windows path into the /c/... form MSYS bash handles without
// backslash ambiguity. Elsewhere it returns the path unchanged.
func msysPath(p string) string {
	if runtime.GOOS != "windows" {
		return p
	}
	q := filepath.ToSlash(p)
	if len(q) >= 2 && q[1] == ':' {
		q = "/" + strings.ToLower(q[:1]) + q[2:]
	}
	return q
}

// envWithOverrides returns os.Environ() with duplicate keys removed and the given KEY=VALUE
// pairs appended (Windows CRT getenv returns the first match, so duplicates must not remain).
func envWithOverrides(pairs ...string) []string {
	drop := make(map[string]bool, len(pairs))
	for _, p := range pairs {
		if k, _, ok := strings.Cut(p, "="); ok {
			drop[strings.ToUpper(k)] = true
		}
	}
	env := make([]string, 0, len(os.Environ())+len(pairs))
	for _, e := range os.Environ() {
		if k, _, ok := strings.Cut(e, "="); ok && drop[strings.ToUpper(k)] {
			continue
		}
		env = append(env, e)
	}
	return append(env, pairs...)
}
