package logview

// End-to-end lock for the cache-friendly merge: the scripts served by /__groksetup.* are executed
// against a temp GROK_HOME with seeded configs, covering every [compaction.pruning] and [features]
// path — append, in-place rewrite, key insertion (mid-file and at EOF), option-off no-op, multi-line
// string/array content that must survive untouched, whitespace-variant table headers, and the
// implicit-definition conflict skips (bare, no-space, and quoted inline-table forms). Every output
// config.toml is parsed by Python's tomllib when available, so "never invalid TOML" is asserted,
// not just substring counts.

import (
	"context"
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
	anchors  [6]string
	ps1      bool
}

var grokScriptVariants = []grokScriptVariant{
	{"ps1", "/__groksetup.ps1", "grok-setup.ps1", grokSetupPS1, grokPS1Anchors, true},
	{"sh", "/__groksetup.sh", "grok-setup.sh", grokSetupSH, grokSHAnchors, false},
}

type grokScriptCase struct {
	name  string
	query string
	seed  map[string]string // files written into GROK_HOME before the first run
	runs  int               // sequential runs with the same baked script; 0 = 1
	// want maps a substring to its exact count in the final config.toml.
	want      map[string]int
	forbidden []string // substrings that must not appear in the final config.toml
	wantOut   []string // substrings that must appear in the combined output of all runs
}

// TestGrokScriptCacheFriendlyMerge runs the baked scripts to prove the two cache-friendly edits
// ([compaction.pruning] retained, [features] title_refresh) only do what they should: append the
// table when absent (idempotent on re-run), rewrite the key in place, insert a missing key into an
// existing table, stay away entirely when the option is off, and skip only the conflicting edit
// (with a warning, exit 0) when the config defines the table implicitly and an explicit table
// would be invalid TOML.
func TestGrokScriptCacheFriendlyMerge(t *testing.T) {
	const q = "?base=http://127.0.0.1:8081/v1&model=fable&catalog=fable&search=fable-search:fable&ctx=131072"
	cacheQ, plainQ := q+"&cache=1", q
	cases := []grokScriptCase{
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
			name:  "models-multiline-content-not-rewritten",
			query: cacheQ,
			seed:  map[string]string{"config.toml": "[models]\nnickname = \"\"\"\ndefault = \"inner\"\n\"\"\"\n"},
			want: map[string]int{
				`default = "inner"`: 1, // inside the multi-line string, untouched
				`default = "fable"`: 1, // the real key, added because the table has none
				`"""`:               2,
			},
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

		// ---- [features] title_refresh = false (cache-friendly)

		{
			name:  "features-append-then-idempotent",
			query: cacheQ,
			runs:  2,
			want: map[string]int{
				"[features]":                 1,
				"title_refresh = false":      1,
				"[compaction.pruning]":       1,
				`retained = "after_request"`: 1,
			},
			wantOut: []string{
				"Added [features] title_refresh = false",
				"Kept features.title_refresh = false", // second run finds the key and keeps it
			},
		},
		{
			name:  "features-rewrite-true",
			query: cacheQ,
			seed:  map[string]string{"config.toml": "[features]\ntitle_refresh = true\n"},
			want: map[string]int{
				"[features]":            1,
				"title_refresh = false": 1,
			},
			forbidden: []string{"title_refresh = true"},
			wantOut:   []string{"Rewrote features.title_refresh"},
		},
		{
			name:  "features-insert-key-into-existing-table",
			query: cacheQ,
			seed:  map[string]string{"config.toml": "[features]\nsession_recap = true\n\n[models]\ndefault = \"old\"\n"},
			want: map[string]int{
				"[features]":            1,
				"session_recap = true":  1,
				"title_refresh = false": 1,
			},
			wantOut: []string{"Added title_refresh = false to existing [features]"},
		},
		{
			name:  "features-insert-key-at-eof",
			query: cacheQ,
			seed:  map[string]string{"config.toml": "[models]\ndefault = \"old\"\n\n[features]\nsession_recap = true\n"},
			want: map[string]int{
				"[features]":            1,
				"title_refresh = false": 1,
				"session_recap = true":  1,
			},
			wantOut: []string{"Added title_refresh = false to existing [features]"},
		},
		{
			name:  "features-rewrite-quoted-key",
			query: cacheQ,
			seed:  map[string]string{"config.toml": "[features]\n\"title_refresh\" = true\n"},
			want: map[string]int{
				"title_refresh = false": 1,
			},
			forbidden: []string{`"title_refresh"`},
			wantOut:   []string{"Rewrote features.title_refresh"},
		},
		{
			name:  "features-spaced-header",
			query: cacheQ,
			seed:  map[string]string{"config.toml": "[features ]\ntitle_refresh = true\n"},
			want: map[string]int{
				"[features ]":           1,
				"[features]":            0,
				"title_refresh = false": 1,
			},
			forbidden: []string{"title_refresh = true"},
			wantOut:   []string{"Rewrote features.title_refresh"},
		},
		{
			name:  "features-option-off-leaves-table-alone",
			query: plainQ,
			seed:  map[string]string{"config.toml": "[features]\ntitle_refresh = true\n"},
			want: map[string]int{
				"[features]":           1,
				"title_refresh = true": 1,
			},
			forbidden: []string{"title_refresh = false"},
		},
		{
			name:  "features-conflict-top-level-dotted-key",
			query: cacheQ,
			seed:  map[string]string{"config.toml": "features.title_refresh = true\n"},
			want: map[string]int{
				"features.title_refresh = true": 1,
				"[compaction.pruning]":          1, // the pruning edit still ran
				"[endpoints]":                   1, // the rest of the install still ran
			},
			forbidden: []string{"[features]"},
			wantOut:   []string{"Cache-friendly edit skipped"},
		},
		{
			name:  "features-conflict-inline-table",
			query: cacheQ,
			seed:  map[string]string{"config.toml": "features = { title_refresh = true }\n"},
			want: map[string]int{
				"features = { title_refresh = true }": 1,
				"[compaction.pruning]":                1,
			},
			forbidden: []string{"[features]"},
			wantOut:   []string{"Cache-friendly edit skipped"},
		},
		{
			name:  "features-conflict-inline-no-space",
			query: cacheQ,
			seed:  map[string]string{"config.toml": "features={title_refresh=true}\n"},
			want: map[string]int{
				"features={title_refresh=true}": 1,
				"[compaction.pruning]":          1,
			},
			forbidden: []string{"[features]"},
			wantOut:   []string{"Cache-friendly edit skipped"},
		},
		{
			name:  "features-conflict-quoted-inline",
			query: cacheQ,
			seed:  map[string]string{"config.toml": `"features" = { title_refresh = true }` + "\n"},
			want: map[string]int{
				`"features" = { title_refresh = true }`: 1,
				"[compaction.pruning]":                  1,
			},
			forbidden: []string{"[features]"},
			wantOut:   []string{"Cache-friendly edit skipped"},
		},
		{
			name:  "features-multiline-content-not-rewritten",
			query: cacheQ,
			seed:  map[string]string{"config.toml": "[features]\nnote = \"\"\"\ntitle_refresh = true\n\"\"\"\n"},
			want: map[string]int{
				"title_refresh = true":  1, // inside the multi-line string, untouched
				"title_refresh = false": 1, // the real key, added because the table has none
				`"""`:                   2,
			},
			wantOut: []string{"Added title_refresh = false to existing [features]"},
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
func grokShell(t *testing.T, ps1 bool) (string, string) {
	t.Helper()
	name := "bash"
	if ps1 {
		if runtime.GOOS != "windows" {
			return "", "ps1 变体只在 Windows 上执行（powershell.exe）"
		}
		name = "powershell.exe"
	}
	p, err := exec.LookPath(name)
	if err != nil {
		return "", "找不到 " + name + "，跳过脚本执行测试"
	}
	return p, ""
}

func runGrokScriptCase(t *testing.T, v grokScriptVariant, shell string, c grokScriptCase) {
	t.Helper()
	dir := t.TempDir()
	home := filepath.Join(dir, "grokhome")
	if err := os.MkdirAll(home, 0o755); err != nil {
		t.Fatalf("创建 GROK_HOME 失败: %v", err)
	}
	for name, content := range c.seed {
		if err := os.WriteFile(filepath.Join(home, name), []byte(content), 0o644); err != nil {
			t.Fatalf("写入种子文件 %s 失败: %v", name, err)
		}
	}
	// Bake through the real handler, exactly like the one-line command the console hands out.
	code, body := serveCodexScript(t, grokScriptHandler(v.tpl, v.anchors, !v.ps1), v.endpoint+c.query)
	if code != http.StatusOK {
		t.Fatalf("烤制 %s 状态码 = %d（应为 200）", v.file, code)
	}
	scriptPath := filepath.Join(dir, v.file)
	if err := os.WriteFile(scriptPath, body, 0o755); err != nil {
		t.Fatalf("写入脚本失败: %v", err)
	}

	runs := c.runs
	if runs == 0 {
		runs = 1
	}
	var allOut strings.Builder
	for i := 0; i < runs; i++ {
		allOut.WriteString(execGrokScript(t, shell, scriptPath, home, v.ps1))
	}

	data, err := os.ReadFile(filepath.Join(home, "config.toml"))
	if err != nil {
		t.Fatalf("读取 config.toml 失败: %v\n脚本输出:\n%s", err, allOut.String())
	}
	text := string(data)
	assertValidTOML(t, filepath.Join(home, "config.toml"), text)
	for s, n := range c.want {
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

// execGrokScript runs one script invocation against home and returns its combined output.
func execGrokScript(t *testing.T, shell, scriptPath, home string, ps1 bool) string {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Minute)
	defer cancel()
	homeEnv, arg := home, scriptPath
	var cmd *exec.Cmd
	if ps1 {
		cmd = exec.CommandContext(ctx, shell, "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", arg)
	} else {
		homeEnv, arg = msysPath(home), msysPath(scriptPath)
		cmd = exec.CommandContext(ctx, shell, arg)
	}
	// XAI_API_KEY stops the ps1 variant from persisting the placeholder into the real User environment.
	cmd.Env = envWithOverrides("GROK_HOME="+homeEnv, "XAI_API_KEY=proxy429")
	cmd.Stdin = strings.NewReader("")
	out, err := cmd.CombinedOutput()
	if err != nil {
		t.Fatalf("脚本执行失败（%s）: %v\n%s", filepath.Base(scriptPath), err, out)
	}
	return string(out)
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
