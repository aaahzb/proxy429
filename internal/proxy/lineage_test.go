package proxy

// lineage_test.go pins the conversation-lineage feature (the web 「#N<-M」 parent tag): a request's parent
// is the earlier same-session flight scoring best on (leading byte-identical elements, then tail-element common
// byte prefix, then full containment, then newest id). Element identity ignores cache_control markers (clients
// migrate breakpoints between turns); interior tail growth is bridged by the tail byte-prefix score.
// The session id (convID) only partitions; the message-hash chain resolves lineage within the partition —
// that split is what makes sub-agent branches and rewinds visible instead of faking one sticky timeline.

import (
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"proxy429/internal/config"
	"proxy429/internal/recorder"
	"strings"
	"testing"
	"time"
)

// anthLineageBody builds a minimal Anthropic-shaped body with the given message payloads (ASCII, no quoting needed).
func anthLineageBody(msgs ...string) []byte {
	var sb strings.Builder
	sb.WriteString(`{"model":"m","messages":[`)
	for i, m := range msgs {
		if i > 0 {
			sb.WriteByte(',')
		}
		sb.WriteString(`{"role":"user","content":"` + m + `"}`)
	}
	sb.WriteString(`]}`)
	return []byte(sb.String())
}

// respLineageBody builds a minimal Responses-shaped body (input array instead of messages).
func respLineageBody(items ...string) []byte {
	var sb strings.Builder
	sb.WriteString(`{"model":"m","input":[`)
	for i, it := range items {
		if i > 0 {
			sb.WriteByte(',')
		}
		sb.WriteString(`{"type":"message","content":"` + it + `"}`)
	}
	sb.WriteString(`]}`)
	return []byte(sb.String())
}

// setupLineageTest isolates the two global lineage candidate pools (active registry + finished ring).
func setupLineageTest(t *testing.T) {
	t.Helper()
	recorder.Flights.Mu.Lock()
	oldM := recorder.Flights.M
	recorder.Flights.M = make(map[uint64]*recorder.Flight)
	recorder.Flights.Mu.Unlock()
	recorder.FinishedMu.Lock()
	oldFinished := recorder.Finished
	recorder.Finished = nil
	recorder.FinishedMu.Unlock()
	t.Cleanup(func() {
		recorder.Flights.Mu.Lock()
		recorder.Flights.M = oldM
		recorder.Flights.Mu.Unlock()
		recorder.FinishedMu.Lock()
		recorder.Finished = oldFinished
		recorder.FinishedMu.Unlock()
	})
}

// regLineageFlight registers a flight and runs the same lineage hook the request handler runs.
func regLineageFlight(t *testing.T, id uint64, convID string, body []byte) *recorder.Flight {
	t.Helper()
	f := &recorder.Flight{ID: id, ConvID: convID, Start: time.Now()}
	recorder.Flights.Register(f)
	recorder.ComputeLineage(f, body)
	return f
}

// regAnonLineageFlight is the deepseek-harness path: no client session id, content-inferred anonymous session.
func regAnonLineageFlight(t *testing.T, id uint64, body []byte) *recorder.Flight {
	t.Helper()
	f := &recorder.Flight{ID: id, Start: time.Now()}
	recorder.Flights.Register(f)
	recorder.ComputeAnonymousLineage(f, body)
	return f
}

func TestLineageLinearChain(t *testing.T) {
	setupLineageTest(t)
	f1 := regLineageFlight(t, 1, "s", anthLineageBody("A"))
	if f1.LastFlight != 0 {
		t.Errorf("首请求 last=%d 应=0", f1.LastFlight)
	}
	f2 := regLineageFlight(t, 2, "s", anthLineageBody("A", "asst1", "B"))
	if f2.LastFlight != 1 {
		t.Errorf("#2 last=%d 应=1", f2.LastFlight)
	}
	f3 := regLineageFlight(t, 3, "s", anthLineageBody("A", "asst1", "B", "asst2", "C"))
	if f3.LastFlight != 2 {
		t.Errorf("#3 last=%d 应=2", f3.LastFlight)
	}
}

func TestLineageSubagentBranchSameSession(t *testing.T) {
	// Sub-agents inherit the session id but run disjoint content: the root links nowhere, its rounds link
	// within the sub-chain, and the main chain resumes across the gap — a tree, not one sticky line.
	setupLineageTest(t)
	regLineageFlight(t, 1, "s", anthLineageBody("A"))       // main #1
	f2 := regLineageFlight(t, 2, "s", anthLineageBody("P")) // sub-agent root: disjoint first message
	if f2.LastFlight != 0 {
		t.Errorf("子代理根 last=%d 应=0", f2.LastFlight)
	}
	f3 := regLineageFlight(t, 3, "s", anthLineageBody("P", "sub1")) // sub-agent round 2
	if f3.LastFlight != 2 {
		t.Errorf("子链 #3 last=%d 应=2", f3.LastFlight)
	}
	f4 := regLineageFlight(t, 4, "s", anthLineageBody("A", "asst1", "B")) // main chain resumes across the gap
	if f4.LastFlight != 1 {
		t.Errorf("主链 #4 last=%d 应=1", f4.LastFlight)
	}
}

func TestLineageRetryIdenticalBody(t *testing.T) {
	setupLineageTest(t)
	regLineageFlight(t, 1, "s", anthLineageBody("A", "B"))
	f2 := regLineageFlight(t, 2, "s", anthLineageBody("A", "B")) // client re-sent the identical body
	if f2.LastFlight != 1 {
		t.Errorf("重试 #2 last=%d 应=1", f2.LastFlight)
	}
	f3 := regLineageFlight(t, 3, "s", anthLineageBody("A", "B", "C")) // #1 and #2 both fully contained: newest wins
	if f3.LastFlight != 2 {
		t.Errorf("#3 last=%d 应=2（并列取最新）", f3.LastFlight)
	}
}

func TestLineageNoSession(t *testing.T) {
	setupLineageTest(t)
	regLineageFlight(t, 1, "", anthLineageBody("A"))
	f2 := regLineageFlight(t, 2, "", anthLineageBody("A", "B"))
	if f2.LastFlight != 0 {
		t.Errorf("无会话标识不应定父，last=%d", f2.LastFlight)
	}
}

func TestLineageCrossSessionSameContent(t *testing.T) {
	setupLineageTest(t)
	regLineageFlight(t, 1, "s1", anthLineageBody("A"))
	f2 := regLineageFlight(t, 2, "s2", anthLineageBody("A", "B")) // same content, another session
	if f2.LastFlight != 0 {
		t.Errorf("跨会话同内容不应定父，last=%d", f2.LastFlight)
	}
}

func TestLineageParentAlreadyFinished(t *testing.T) {
	// The usual case: the parent request completed (and left the active registry) before the child arrives.
	setupLineageTest(t)
	f1 := regLineageFlight(t, 1, "s", anthLineageBody("A"))
	recorder.Flights.Unregister(1)
	recorder.FinishedMu.Lock()
	recorder.Finished = append(recorder.Finished, recorder.FinishedFlight{ID: 1, ConvID: "s", MsgHashes: f1.MsgHashes})
	recorder.FinishedMu.Unlock()
	f2 := regLineageFlight(t, 2, "s", anthLineageBody("A", "B"))
	if f2.LastFlight != 1 {
		t.Errorf("父流已归档 last=%d 应=1", f2.LastFlight)
	}
}

func TestLineageResponsesInputArray(t *testing.T) {
	setupLineageTest(t)
	regLineageFlight(t, 1, "conv-1", respLineageBody("a"))
	f2 := regLineageFlight(t, 2, "conv-1", respLineageBody("a", "b", "c"))
	if f2.LastFlight != 1 {
		t.Errorf("Responses input 链 last=%d 应=1", f2.LastFlight)
	}
}

func TestLineageDegenerateBodies(t *testing.T) {
	setupLineageTest(t)
	f1 := regLineageFlight(t, 1, "s", []byte("not json"))
	if len(f1.MsgHashes) != 0 || f1.LastFlight != 0 {
		t.Errorf("非 JSON 不应产生血缘：hashes=%d last=%d", len(f1.MsgHashes), f1.LastFlight)
	}
	f2 := regLineageFlight(t, 2, "s", []byte(`{"model":"m"}`))
	if len(f2.MsgHashes) != 0 || f2.LastFlight != 0 {
		t.Errorf("无 messages/input 不应产生血缘：hashes=%d last=%d", len(f2.MsgHashes), f2.LastFlight)
	}
}

// anthRawBody builds an Anthropic-shaped body from raw message JSON literals (for tests that
// need block-array content, cache_control markers, etc. — things anthLineageBody can't express).
func anthRawBody(msgs ...string) []byte {
	return []byte(`{"model":"m","messages":[` + strings.Join(msgs, ",") + `]}`)
}

func TestLineageCacheControlMigration(t *testing.T) {
	// Claude Code migrates ephemeral cache breakpoints between turns: the same logical element
	// arrives carrying the marker in one request and bare in the next. Hashing must ignore markers,
	// or every such turn breaks the chain (this is what killed lineage in production).
	setupLineageTest(t)
	regLineageFlight(t, 1, "s", anthRawBody(`{"role":"user","content":[{"type":"text","text":"A","cache_control":{"type":"ephemeral"}}]}`))
	f2 := regLineageFlight(t, 2, "s", anthRawBody(
		`{"role":"user","content":[{"type":"text","text":"A"}]}`,
		`{"role":"assistant","content":[{"type":"text","text":"a1"}]}`,
	))
	if f2.LastFlight != 1 {
		t.Errorf("断点迁移不应断链：#2 last=%d 应=1", f2.LastFlight)
	}
	// Marker in first position and carrying a ttl member — same normalization must apply.
	regLineageFlight(t, 3, "s", anthRawBody(`{"role":"user","content":[{"cache_control":{"type":"ephemeral","ttl":"1h"},"type":"text","text":"B"}]}`))
	f4 := regLineageFlight(t, 4, "s", anthRawBody(
		`{"role":"user","content":[{"type":"text","text":"B"}]}`,
		`{"role":"assistant","content":[{"type":"text","text":"b1"}]}`,
	))
	if f4.LastFlight != 3 {
		t.Errorf("首键位置/ttl 标记不应断链：#4 last=%d 应=3", f4.LastFlight)
	}
}

// TestLineageDateStampRollover covers a conversation continued after midnight: Grok Build stamps
// "Today's date: ..." into its injected <user_info> preamble (the first user element), so the element's raw
// bytes changed overnight even though the history is the same. The volatile stamp value is blanked before
// hashing, so #2 still links to #1 across the day boundary; a real change to the element still does not link.
func TestLineageDateStampRollover(t *testing.T) {
	setupLineageTest(t)
	env := func(date string) string {
		return `{"role":"user","content":[{"type":"text","text":"\u003cuser_info\u003e\nOS Version: win32\n\nToday's date: ` + date + `\n\nTerminals folder: C:\\\\x\n\u003c/user_info\u003e"}]}`
	}
	f1 := regLineageFlight(t, 1, "s", anthRawBody(env("Monday Dec 21, 2026")))
	if f1.LastFlight != 0 {
		t.Errorf("首请求 last=%d 应=0", f1.LastFlight)
	}
	f2 := regLineageFlight(t, 2, "s", anthRawBody(
		env("Tuesday Dec 22, 2026"),
		`{"role":"assistant","content":"a1"}`,
		`{"role":"user","content":"B"}`,
	))
	if f2.LastFlight != 1 {
		t.Errorf("跨午夜日期戳不应断链：#2 last=%d 应=1", f2.LastFlight)
	}
	f3 := regLineageFlight(t, 3, "s", anthRawBody(
		env("Wednesday Dec 23, 2026"),
		`{"role":"assistant","content":"a1"}`,
		`{"role":"user","content":"B"}`,
		`{"role":"assistant","content":"a2"}`,
		`{"role":"user","content":"C"}`,
	))
	if f3.LastFlight != 2 {
		t.Errorf("多日续写应逐轮成链：#3 last=%d 应=2", f3.LastFlight)
	}
	// The mask only blanks the stamp value: an otherwise-different preamble element still hashes differently
	// (changing the OS line must not become equal to the env above).
	f4 := regLineageFlight(t, 4, "s", anthRawBody(
		`{"role":"user","content":[{"type":"text","text":"\u003cuser_info\u003e\nOS Version: linux\n\nToday's date: Tuesday Dec 22, 2026\n\nTerminals folder: C:\\\\x\n\u003c/user_info\u003e"}]}`,
	))
	if f4.LastFlight != 0 {
		t.Errorf("非日期部分的差异不应被抹平：#4 last=%d 应=0", f4.LastFlight)
	}
}

// TestLineageGitStatusRollover covers the injected <git_status> snapshot: Grok Build refreshes that block with
// the current working-tree status, so a turn sent after editing files carries a different first element even
// though the conversation continues (production: #46 → #48 broke here, and the upstream prefix cache missed too).
// The snapshot body is blanked before hashing — literal <git_status> tags on the downstream body and the
// JSON-escaped \u003c...\u003e spelling on the re-marshalled Anthropic body — so the chain survives; a change
// outside the block still prevents a link.
func TestLineageGitStatusRollover(t *testing.T) {
	setupLineageTest(t)
	esc := func(status string) string {
		return `{"role":"user","content":[{"type":"text","text":"\u003cuser_info\u003e\nOS Version: win32\n\u003c/user_info\u003e\n\n\u003cgit_status\u003e\n` + status + `\n\u003c/git_status\u003e\n\n\u003cagent_transcripts\u003e\nstable tail\n\u003c/agent_transcripts\u003e"}]}`
	}
	raw := func(status string) string {
		return `{"role":"user","content":[{"type":"text","text":"<user_info>\nOS Version: win32\n</user_info>\n\n<git_status>\n` + status + `\n</git_status>\n\n<agent_transcripts>\nstable tail\n</agent_transcripts>"}]}`
	}
	f1 := regLineageFlight(t, 1, "s", anthRawBody(esc(`## main...origin/main\n?? tmp/`)))
	if f1.LastFlight != 0 {
		t.Errorf("首请求 last=%d 应=0", f1.LastFlight)
	}
	f2 := regLineageFlight(t, 2, "s", anthRawBody(
		esc(`## main...origin/main\n M internal/logview/page.go\n?? tmp/`),
		`{"role":"assistant","content":"a1"}`,
		`{"role":"user","content":"B"}`,
	))
	if f2.LastFlight != 1 {
		t.Errorf("git_status 快照刷新不应断链（转义标签）：#2 last=%d 应=1", f2.LastFlight)
	}
	f3 := regLineageFlight(t, 3, "s", anthRawBody(
		raw(`## main...origin/main\n M another.go\n?? tmp/`),
		`{"role":"assistant","content":"a1"}`,
		`{"role":"user","content":"B"}`,
	))
	if f3.LastFlight != 0 {
		t.Errorf("裸 <git_status> 形式与转义形式来自不同请求体形态，不应互相链上：#3 last=%d 应=0", f3.LastFlight)
	}
	f4 := regLineageFlight(t, 4, "s", anthRawBody(
		raw(`## main...origin/main\n M another.go\n?? tmp/`),
		`{"role":"assistant","content":"a1"}`,
		`{"role":"user","content":"B"}`,
		`{"role":"assistant","content":"a2"}`,
		`{"role":"user","content":"C"}`,
	))
	if f4.LastFlight != 3 {
		t.Errorf("裸标签形态的续轮应链向 #3：#4 last=%d 应=3", f4.LastFlight)
	}
	f5 := regLineageFlight(t, 5, "s", anthRawBody(
		`{"role":"user","content":[{"type":"text","text":"\u003cuser_info\u003e\nOS Version: linux\n\u003c/user_info\u003e\n\n\u003cgit_status\u003e\nidentical\n\u003c/git_status\u003e\n\n\u003cagent_transcripts\u003e\nstable tail\n\u003c/agent_transcripts\u003e"}]}`,
		`{"role":"assistant","content":"a1"}`,
		`{"role":"user","content":"B"}`,
	))
	if f5.LastFlight != 0 {
		t.Errorf("快照块之外的差异不应被抹平：#5 last=%d 应=0", f5.LastFlight)
	}
}

func TestLineageTailElementGrowth(t *testing.T) {
	// Between turns the client grows the LAST message's content array interiorly (new blocks land
	// before a trailing block, so the grown element is not even a byte prefix extension). The grown
	// parent must outrank a shorter fully-contained ancestor via the tail element's common byte prefix.
	setupLineageTest(t)
	regLineageFlight(t, 1, "s", anthRawBody(`{"role":"user","content":[{"type":"text","text":"root"}]}`))
	regLineageFlight(t, 2, "s", anthRawBody(
		`{"role":"user","content":[{"type":"text","text":"root"}]}`,
		`{"role":"user","content":[{"type":"text","text":"X"},{"type":"text","text":"TAILBLOCK"}]}`,
	))
	f3 := regLineageFlight(t, 3, "s", anthRawBody(
		`{"role":"user","content":[{"type":"text","text":"root"}]}`,
		`{"role":"user","content":[{"type":"text","text":"X"},{"type":"text","text":"NEWBLOCK"},{"type":"text","text":"TAILBLOCK"}]}`,
	))
	if f3.LastFlight != 2 {
		t.Errorf("尾元素内部生长应链向生长父：#3 last=%d 应=2", f3.LastFlight)
	}
}

func TestLineageRewindPrefersContainedAncestor(t *testing.T) {
	// Rewind (fork off an earlier point): the child shares a 2-element prefix with both the branch
	// tip [A,B,C,D] and the forked-from state [A,B]; equal scores must prefer the fully contained one.
	setupLineageTest(t)
	regLineageFlight(t, 1, "s", anthLineageBody("A", "B", "C", "D"))
	regLineageFlight(t, 2, "s", anthLineageBody("A", "B"))
	f3 := regLineageFlight(t, 3, "s", anthLineageBody("A", "B", "X"))
	if f3.LastFlight != 2 {
		t.Errorf("回溯分叉应链向被完整包含的祖先：#3 last=%d 应=2", f3.LastFlight)
	}
}

func TestLineageShapePrefixNotEnough(t *testing.T) {
	// Two unrelated same-session openings share the JSON shape's leading bytes but no whole element:
	// zero full elements must never link, no matter how long the tail byte prefix looks.
	setupLineageTest(t)
	regLineageFlight(t, 1, "s", anthLineageBody("A"))
	f2 := regLineageFlight(t, 2, "s", anthLineageBody("B"))
	if f2.LastFlight != 0 {
		t.Errorf("仅有 JSON 外壳字节相同不应定父：#2 last=%d 应=0", f2.LastFlight)
	}
}

func TestAnonymousLineageChain(t *testing.T) {
	// deepseek-harness's pi-ai lane sends no session id: the first request mints an anonymous session id and
	// later prefix-sharing turns inherit it, so both the 「#N<-M」 tag and the cache-age anchor work.
	setupLineageTest(t)
	f1 := regAnonLineageFlight(t, 1, anthLineageBody("A"))
	if f1.LastFlight != 0 {
		t.Errorf("匿名首请求 last=%d 应=0", f1.LastFlight)
	}
	if !strings.HasPrefix(f1.ConvID, "anon:") {
		t.Fatalf("匿名首请求应铸出 anon: id，实际 %q", f1.ConvID)
	}
	f2 := regAnonLineageFlight(t, 2, anthLineageBody("A", "asst1", "B"))
	if f2.LastFlight != 1 || f2.ConvID != f1.ConvID {
		t.Errorf("匿名第 2 轮应继承首轮 id：last=%d conv=%q，want 1/%q", f2.LastFlight, f2.ConvID, f1.ConvID)
	}
	if got := recorder.ConvKeyOf(f2); got != f1.ConvID+"|" {
		t.Errorf("匿名会话的缓存年龄锚键 = %q，want %q", got, f1.ConvID+"|")
	}
	f3 := regAnonLineageFlight(t, 3, anthLineageBody("A", "asst1", "B", "asst2", "C"))
	if f3.LastFlight != 2 || f3.ConvID != f1.ConvID {
		t.Errorf("匿名第 3 轮应链向第 2 轮：last=%d conv=%q，want 2/%q", f3.LastFlight, f3.ConvID, f1.ConvID)
	}
}

func TestAnonymousLineageSeparateConversations(t *testing.T) {
	setupLineageTest(t)
	a1 := regAnonLineageFlight(t, 1, anthLineageBody("A"))
	b1 := regAnonLineageFlight(t, 2, anthLineageBody("P")) // unrelated opening: its own anonymous session
	if b1.LastFlight != 0 || b1.ConvID == a1.ConvID {
		t.Errorf("无关开头应另起匿名会话：last=%d conv=%q（a=%q）", b1.LastFlight, b1.ConvID, a1.ConvID)
	}
	b2 := regAnonLineageFlight(t, 3, anthLineageBody("P", "sub1"))
	if b2.LastFlight != 2 || b2.ConvID != b1.ConvID {
		t.Errorf("B 会话续轮应链向 B 首轮：last=%d conv=%q，want 2/%q", b2.LastFlight, b2.ConvID, b1.ConvID)
	}
	a2 := regAnonLineageFlight(t, 4, anthLineageBody("A", "asst1", "B"))
	if a2.LastFlight != 1 || a2.ConvID != a1.ConvID {
		t.Errorf("A 会话续轮应链回 A 首轮（跨过 B）：last=%d conv=%q，want 1/%q", a2.LastFlight, a2.ConvID, a1.ConvID)
	}
}

func TestAnonymousLineageIgnoresExplicitSessions(t *testing.T) {
	// A request carrying a real client session id must never be picked as the parent of an anonymous one,
	// and the anonymous fallback must not disturb the explicit-id partition.
	setupLineageTest(t)
	regLineageFlight(t, 1, "claude-sess", anthLineageBody("A"))
	f2 := regAnonLineageFlight(t, 2, anthLineageBody("A", "B"))
	if f2.LastFlight != 0 {
		t.Errorf("匿名请求不应链向带显式会话 id 的流：last=%d 应=0", f2.LastFlight)
	}
	// Reverse direction: an explicit-session request must not link to an anonymous flight either.
	f3 := regLineageFlight(t, 3, "other-sess", anthLineageBody("A", "B"))
	if f3.LastFlight != 0 {
		t.Errorf("显式会话请求不应链向匿名流：last=%d 应=0", f3.LastFlight)
	}
}

// sseWithSignature builds an Anthropic SSE chunk carrying one thinking signature_delta.
func sseWithSignature(sig string) []byte {
	return []byte("event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"" + sig + "\"}}\n\n")
}

// archLineageFlight archives an active flight through the real AddFinished hook (also computing ReplySigs).
func archLineageFlight(f *recorder.Flight) {
	f.Status = 200
	recorder.Flights.Unregister(f.ID)
	recorder.AddFinished(f)
}

func TestAnonymousLineageIdenticalOpeningsSeparate(t *testing.T) {
	// Two new conversations opening with the very same message: the second must start its own anonymous
	// session (not link to the first), and their follow-ups must chain to their own opening by matching the
	// assistant thinking signature replayed after the shared prefix.
	setupLineageTest(t)
	hello := anthLineageBody("hello")
	f1 := regAnonLineageFlight(t, 1, hello)
	f2 := regAnonLineageFlight(t, 2, hello)
	if f2.LastFlight != 0 || f2.ConvID == f1.ConvID {
		t.Fatalf("同开头的新会话应另起匿名会话：last=%d conv=%q（首会话=%q）", f2.LastFlight, f2.ConvID, f1.ConvID)
	}
	f1.AppendContent(sseWithSignature("sig-A"))
	f2.AppendContent(sseWithSignature("sig-B"))
	archLineageFlight(f1)
	archLineageFlight(f2)

	followBody := func(sig, next string) []byte {
		return anthRawBody(
			`{"role":"user","content":"hello"}`,
			`{"role":"assistant","content":[{"type":"thinking","thinking":"t","signature":"`+sig+`"},{"type":"text","text":"reply"}]}`,
			`{"role":"user","content":"`+next+`"}`,
		)
	}
	f3 := regAnonLineageFlight(t, 3, followBody("sig-A", "A2"))
	if f3.LastFlight != 1 || f3.ConvID != f1.ConvID {
		t.Errorf("A 的续轮应链向 A 首轮：last=%d conv=%q，want 1/%q", f3.LastFlight, f3.ConvID, f1.ConvID)
	}
	f4 := regAnonLineageFlight(t, 4, followBody("sig-B", "B2"))
	if f4.LastFlight != 2 || f4.ConvID != f2.ConvID {
		t.Errorf("B 的续轮应链向 B 首轮：last=%d conv=%q，want 2/%q", f4.LastFlight, f4.ConvID, f2.ConvID)
	}
}

func TestAnonymousLineageStrictExtension(t *testing.T) {
	// A new conversation that merely shares an opening (or opening preamble) with an older, longer
	// conversation is shorter / diverges before that conversation's end: it must not attach to it.
	setupLineageTest(t)
	old := regAnonLineageFlight(t, 1, anthRawBody(
		`{"role":"user","content":"hello"}`,
		`{"role":"user","content":"<system-reminder>time T1</system-reminder>"}`,
		`{"role":"assistant","content":"reply"}`,
	))
	if old.ConvID == "" {
		t.Fatal("旧会话应有匿名 id")
	}
	// Shorter opening sharing element 0 with a longer candidate: not an extension.
	f2 := regAnonLineageFlight(t, 2, anthRawBody(
		`{"role":"user","content":"hello"}`,
		`{"role":"user","content":"<system-reminder>time T2</system-reminder>"}`,
	))
	if f2.LastFlight != 0 || f2.ConvID == old.ConvID {
		t.Errorf("仅共享开头的新会话不应链向旧会话：last=%d conv=%q", f2.LastFlight, f2.ConvID)
	}
	// Longer body that shares a two-element prefix but diverges at the candidate's last element: not an extension.
	f3 := regAnonLineageFlight(t, 3, anthRawBody(
		`{"role":"user","content":"hello"}`,
		`{"role":"user","content":"<system-reminder>time T1</system-reminder>"}`,
		`{"role":"assistant","content":"other"}`,
		`{"role":"user","content":"more"}`,
	))
	if f3.LastFlight != 0 || f3.ConvID == old.ConvID || f3.ConvID == f2.ConvID {
		t.Errorf("分叉的不同会话不应链向旧会话：last=%d conv=%q", f3.LastFlight, f3.ConvID)
	}
	// Proper continuation (old's full chain is a strict prefix): links.
	f4 := regAnonLineageFlight(t, 4, anthRawBody(
		`{"role":"user","content":"hello"}`,
		`{"role":"user","content":"<system-reminder>time T1</system-reminder>"}`,
		`{"role":"assistant","content":"reply"}`,
		`{"role":"user","content":"next"}`,
	))
	if f4.LastFlight != 1 || f4.ConvID != old.ConvID {
		t.Errorf("严格前缀延续应链向旧会话：last=%d conv=%q，want 1/%q", f4.LastFlight, f4.ConvID, old.ConvID)
	}
}

func TestAnonymousLineageRetrySameBodyNewRoot(t *testing.T) {
	// An identical body is never treated as a child (it could be another new conversation); both flights
	// keep separate anonymous sessions.
	setupLineageTest(t)
	body := anthLineageBody("same")
	f1 := regAnonLineageFlight(t, 1, body)
	f2 := regAnonLineageFlight(t, 2, body)
	if f1.LastFlight != 0 || f2.LastFlight != 0 || f1.ConvID == f2.ConvID {
		t.Errorf("相同 body 不应互链：last=%d/%d conv=%q/%q", f1.LastFlight, f2.LastFlight, f1.ConvID, f2.ConvID)
	}
}

func TestDeepSeekHarnessUADetection(t *testing.T) {
	yes := []string{
		"deepseek-harness/0.2.3 (+https://github.com/deepseek-ai/deepseek-harness)",
		"deepseek-harness/0.2.3-rc.4 (+https://github.com/deepseek-ai/deepseek-harness) dsh-profile/web",
		"DEEPSEEK-HARNESS/1.0",
	}
	no := []string{"", "claude-cli/2.0.0 (external, cli)", "pi/1.0 (win32; node/v22; x64)", "curl/8.0"}
	for _, ua := range yes {
		if !isDeepSeekHarnessUA(ua) {
			t.Errorf("isDeepSeekHarnessUA(%q) = false, want true", ua)
		}
	}
	for _, ua := range no {
		if isDeepSeekHarnessUA(ua) {
			t.Errorf("isDeepSeekHarnessUA(%q) = true, want false", ua)
		}
	}
}

// TestAnonymousLineageEndToEnd drives deepseek-harness-shaped requests through the real handler: with the
// harness User-Agent and no metadata, the second turn must archive with last=#1 and a counting cacheAge
// (instead of a bare #N and "-"), while an identical pair without that User-Agent stays parentless.
func TestAnonymousLineageEndToEnd(t *testing.T) {
	resetStats()
	oldCfg := config.Current()
	defer config.Store(oldCfg)
	oldFinished := recorder.Finished
	defer func() {
		recorder.FinishedMu.Lock()
		recorder.Finished = oldFinished
		recorder.FinishedMu.Unlock()
	}()

	upstream := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_, _ = io.ReadAll(r.Body)
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(http.StatusOK)
		_, _ = io.WriteString(w, compactionUpstreamSSE)
	}))
	defer upstream.Close()
	config.Store(&config.Config{Upstream: upstream.URL, MaxRetries: 0, TotalBudgetSec: 10, RecentSampleWindow: 5})

	proxySrv := httptest.NewServer(http.HandlerFunc(handler))
	defer proxySrv.Close()
	console := compactionConsoleServer(t)

	post := func(body, ua string) {
		t.Helper()
		req, err := http.NewRequest(http.MethodPost, proxySrv.URL+"/v1/messages", strings.NewReader(body))
		if err != nil {
			t.Fatal(err)
		}
		req.Header.Set("Content-Type", "application/json")
		if ua != "" {
			req.Header.Set("User-Agent", ua)
		}
		resp, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatalf("POST /v1/messages: %v", err)
		}
		_, _ = io.Copy(io.Discard, resp.Body)
		resp.Body.Close()
	}
	const dshUA = "deepseek-harness/0.2.3 (+https://github.com/deepseek-ai/deepseek-harness)"
	post(`{"model":"deepseek-flash","stream":true,"messages":[{"role":"user","content":"A"}]}`, dshUA)
	post(`{"model":"deepseek-flash","stream":true,"messages":[{"role":"user","content":"A"},{"role":"assistant","content":"a1"},{"role":"user","content":"B"}]}`, dshUA)

	type row struct {
		ID         uint64 `json:"id"`
		Last       uint64 `json:"last"`
		CacheAge   string `json:"cacheAge"`
		CacheRead  int64  `json:"cacheRead"`
		CacheCount int64  `json:"cacheCreation"`
	}
	readRows := func() []row {
		t.Helper()
		resp, err := http.Get(console.URL + "/__recentflights")
		if err != nil {
			t.Fatalf("GET /__recentflights: %v", err)
		}
		defer resp.Body.Close()
		var d struct {
			List []row `json:"list"`
		}
		if err := json.NewDecoder(resp.Body).Decode(&d); err != nil {
			t.Fatalf("decode /__recentflights: %v", err)
		}
		return d.List
	}
	waitRow := func(id uint64, ok func(row) bool) row {
		t.Helper()
		deadline := time.Now().Add(3 * time.Second)
		for {
			for _, r := range readRows() {
				if r.ID == id {
					if ok(r) {
						return r
					}
					break
				}
			}
			if time.Now().After(deadline) {
				t.Fatalf("stream #%d did not archive with the expected lineage/cacheAge; recent=%+v", id, readRows())
			}
			time.Sleep(20 * time.Millisecond)
		}
	}
	r1 := waitRow(1, func(r row) bool { return r.ID == 1 })
	if r1.Last != 0 {
		t.Errorf("DSH 首轮 last=%d 应=0", r1.Last)
	}
	r2 := waitRow(2, func(r row) bool { return r.ID == 2 && r.CacheAge != "-" })
	if r2.Last != 1 {
		t.Errorf("DSH 第 2 轮 last=%d 应=1（#2<-1）", r2.Last)
	}
	if !strings.Contains(r2.CacheAge, ":") {
		t.Errorf("DSH 第 2 轮 cacheAge = %q，应为计时的 m:ss", r2.CacheAge)
	}

	// Negative control: the same two bodies without the harness User-Agent stay parentless and cacheAge-less.
	post(`{"model":"deepseek-flash","stream":true,"messages":[{"role":"user","content":"C"}]}`, "")
	post(`{"model":"deepseek-flash","stream":true,"messages":[{"role":"user","content":"C"},{"role":"assistant","content":"c1"},{"role":"user","content":"D"}]}`, "")
	r3 := waitRow(3, func(r row) bool { return r.ID == 3 })
	r4 := waitRow(4, func(r row) bool { return r.ID == 4 })
	if r3.Last != 0 || r4.Last != 0 {
		t.Errorf("非 DSH 无会话标识仍不应定父：last=%d/%d", r3.Last, r4.Last)
	}
	if r3.CacheAge != "-" || r4.CacheAge != "-" {
		t.Errorf("非 DSH 无会话标识 cacheAge 应为 -：%q/%q", r3.CacheAge, r4.CacheAge)
	}
}
