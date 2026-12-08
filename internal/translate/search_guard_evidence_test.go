package translate

import (
	"encoding/json"
	"testing"
)

// TestAnthropicSearchEvidence locks the buffered-path half of the empty-search guard's detector: "the
// upstream demonstrably ran web_search" plus how many source URLs its result blocks carried. The SSE state
// machine accumulates the same two facts as it streams; this is the non-streaming counterpart.
func TestAnthropicSearchEvidence(t *testing.T) {
	cases := []struct {
		name        string
		content     string
		wantUsed    bool
		wantSources int
	}{
		{"empty result", `[{"type":"web_search_tool_result","content":[]}]`, true, 0},
		{"one source", `[{"type":"web_search_tool_result","content":[{"url":"https://a.example"}]}]`, true, 1},
		{"two sources one blank", `[{"type":"web_search_tool_result","content":[{"url":"https://a.example"},{"url":"https://b.example"},{"url":""}]}]`, true, 2},
		{"search use only", `[{"type":"server_tool_use","name":"web_search","input":{"query":"q"}}]`, true, 0},
		{"other server tool", `[{"type":"server_tool_use","name":"code_execution","input":{}}]`, false, 0},
		{"plain text", `[{"type":"text","text":"no search here"}]`, false, 0},
		{"null content", `null`, false, 0},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			var msg map[string]interface{}
			if err := json.Unmarshal([]byte(`{"content":`+tc.content+`}`), &msg); err != nil {
				t.Fatalf("fixture: %v", err)
			}
			used, sources := anthropicSearchEvidence(msg)
			if used != tc.wantUsed || sources != tc.wantSources {
				t.Errorf("evidence = (%v,%d), want (%v,%d)", used, sources, tc.wantUsed, tc.wantSources)
			}
		})
	}
}

// TestEmptySearchRequiresBothHalves pins the conservative stance of the guard's trigger: a search that
// never ran (no search evidence) is not an empty search, and any source at all disarms the replacement.
func TestEmptySearchRequiresBothHalves(t *testing.T) {
	cases := []struct {
		name    string
		used    bool
		sources int
		want    bool
	}{
		{"search ran and found nothing", true, 0, true},
		{"search ran and found something", true, 1, false},
		{"no search at all", false, 0, false},
	}
	for _, tc := range cases {
		s := &anthToRespStream{searchUsed: tc.used, searchSources: tc.sources}
		if got := s.emptySearch(); got != tc.want {
			t.Errorf("%s: emptySearch() = %v, want %v", tc.name, got, tc.want)
		}
	}
}
