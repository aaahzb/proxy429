package recorder

import (
	"bytes"
	"encoding/json"
	"fmt"
	"hash/fnv"
	"strings"

	"proxy429/internal/jsonutil"
)

// lineageHashCap bounds one flight's stored message hashes (a memory guard for pathological histories);
// beyond the cap the chain simply stops lengthening (prefix matching up to the cap still works).
const lineageHashCap = 4096

// lineageTailCap bounds each flight's stored copy of its chain's last element (normalized raw bytes), kept so a
// candidate whose divergence point is exactly its own last element can still earn a tail byte-prefix score.
const lineageTailCap = 32 << 10

// stripCacheControl removes "cache_control":{...} members from a raw JSON fragment. Claude Code migrates ephemeral
// cache breakpoints between turns, so the same logical element replays with the marker added, moved, or removed;
// lineage hashing must ignore markers or every such turn breaks the chain. Works on raw bytes without parsing:
// match the key, skip whitespace and the colon, balanced-scan the object (string-aware), then swallow one adjacent
// comma (the preceding one when present, else the following one). JSON string contents are safe: inside a string the
// key's quotes arrive escaped (\"), so the literal key never matches there. Content that legitimately holds such a
// member (e.g. a tool input_schema) normalizes identically on both sides of a comparison, so equality is unaffected.
func stripCacheControl(b []byte) []byte {
	key := []byte(`"cache_control"`)
	for i := 0; i < len(b); {
		j := bytes.Index(b[i:], key)
		if j < 0 {
			break
		}
		start := i + j
		m := start + len(key)
		for m < len(b) && (b[m] == ' ' || b[m] == '\t' || b[m] == '\r' || b[m] == '\n') {
			m++
		}
		if m >= len(b) || b[m] != ':' {
			i = start + len(key) // Not a member shaped like a marker; skip past the key.
			continue
		}
		m++
		for m < len(b) && (b[m] == ' ' || b[m] == '\t' || b[m] == '\r' || b[m] == '\n') {
			m++
		}
		if m >= len(b) || b[m] != '{' {
			i = start + len(key)
			continue
		}
		// Balanced scan for the object's end (string-aware; marker objects are small and flat in practice).
		depth, inStr, esc, end := 0, false, false, -1
		for p := m; p < len(b); p++ {
			c := b[p]
			if inStr {
				switch {
				case esc:
					esc = false
				case c == '\\':
					esc = true
				case c == '"':
					inStr = false
				}
				continue
			}
			switch c {
			case '"':
				inStr = true
			case '{':
				depth++
			case '}':
				depth--
				if depth == 0 {
					end = p + 1
				}
			}
			if end >= 0 {
				break
			}
		}
		if end < 0 {
			break // Unbalanced (truncated fragment): leave the remainder untouched.
		}
		// Swallow one adjacent comma so a removed member leaves no dangling separator.
		if start > 0 && b[start-1] == ',' {
			start--
		} else if end < len(b) && b[end] == ',' {
			end++
		}
		b = append(b[:start], b[end:]...)
		i = start // Content shifted left; rescan from the removal point for further markers.
	}
	return b
}

// stripVolatileEnvBlocks blanks the parts of raw message-element bytes that the client regenerates from live
// environment state even though the conversation itself is unchanged — both would otherwise break the lineage
// chain on the first element: the "Today's date: ..." stamp in the injected <user_info> preamble (rolls over at
// midnight), and the body of the injected <git_status> snapshot (re-rendered with the current working-tree
// status, so any edited file changes it). Tags and keys stay, so the element keeps its shape and only the
// volatile payload is removed. Both spellings are handled because hashing runs on raw element bytes: literal
// <...> (the client's downstream Responses body) and the JSON-escaped \u003c...\u003e produced when the
// Anthropic-bound body is marshalled.
func stripVolatileEnvBlocks(b []byte) []byte {
	if !bytes.Contains(b, []byte("git_status")) && !bytes.Contains(b, []byte("Today's date:")) {
		return b
	}
	return stripDateStampValue(stripGitStatusBody(b))
}

// gitStatusMarks pairs the open and close tag spellings of the injected git-status snapshot.
var gitStatusMarks = [][2][]byte{
	{[]byte(`\u003cgit_status\u003e`), []byte(`\u003c/git_status\u003e`)},
	{[]byte(`<git_status>`), []byte(`</git_status>`)},
}

// stripGitStatusBody removes whatever sits between a <git_status> open tag and its matching close tag,
// keeping both tags. Unclosed blocks are left untouched.
func stripGitStatusBody(b []byte) []byte {
	var out []byte
	for i := 0; i < len(b); {
		openIdx, openLen, closeMark := -1, 0, []byte(nil)
		for _, m := range gitStatusMarks {
			if j := bytes.Index(b[i:], m[0]); j >= 0 {
				if p := i + j; openIdx < 0 || p < openIdx {
					openIdx, openLen, closeMark = p, len(m[0]), m[1]
				}
			}
		}
		if openIdx < 0 {
			out = append(out, b[i:]...)
			break
		}
		bodyStart := openIdx + openLen
		rel := bytes.Index(b[bodyStart:], closeMark)
		if rel < 0 {
			out = append(out, b[i:]...)
			break
		}
		out = append(out, b[i:bodyStart]...)
		i = bodyStart + rel // keep the close tag and continue after the block
	}
	return out
}

// stripDateStampValue blanks the value of a "Today's date: ..." stamp inside raw message-element bytes: after
// the key it skips spaces and drops bytes up to the closing quote or the line break (a literal newline, or the
// backslash that starts a JSON escape such as \n), so the stamp's key stays but the day-dependent text is gone.
func stripDateStampValue(b []byte) []byte {
	const key = "Today's date:"
	if !bytes.Contains(b, []byte(key)) {
		return b
	}
	var out []byte
	for i := 0; i < len(b); {
		j := bytes.Index(b[i:], []byte(key))
		if j < 0 {
			out = append(out, b[i:]...)
			break
		}
		start := i + j
		out = append(out, b[i:start+len(key)]...)
		p := start + len(key)
		for p < len(b) && (b[p] == ' ' || b[p] == '\t') {
			p++
		}
		for p < len(b) && b[p] != '"' && b[p] != '\\' && b[p] != '\n' && b[p] != '\r' {
			p++
		}
		i = p
	}
	return out
}

// hashLineage normalizes (cache_control markers stripped, volatile environment blocks blanked) and hashes each
// element of the request's message array (Anthropic "messages" or Responses "input") into the flight's lineage
// chain (fnv64a per element). Apart from breakpoint migration, the midnight date-stamp rollover, git-status
// snapshot refreshes, and interior tail growth (see findLineageParent), clients replay history byte-identically,
// so normalized raw bytes are a stable element identity; the body is never fully decoded. Returns the normalized
// elements and their hashes (nil for non-JSON bodies or bodies without a message array).
func hashLineage(body []byte) ([][]byte, []uint64) {
	spans, ok := jsonutil.LocateTopFields(body)
	if !ok {
		return nil, nil
	}
	for _, s := range spans {
		if s.Name != "messages" && s.Name != "input" {
			continue
		}
		var raw []json.RawMessage
		if json.Unmarshal(body[s.ValStart:s.ValEnd], &raw) != nil || len(raw) == 0 {
			return nil, nil
		}
		n := min(len(raw), lineageHashCap)
		elems := make([][]byte, 0, n)
		hashes := make([]uint64, 0, n)
		for i, e := range raw {
			if i >= lineageHashCap {
				break
			}
			norm := stripVolatileEnvBlocks(stripCacheControl(e))
			h := fnv.New64a()
			_, _ = h.Write(norm)
			elems = append(elems, norm)
			hashes = append(hashes, h.Sum64())
		}
		return elems, hashes
	}
	return nil, nil
}

// commonPrefixLen returns the length of the leading byte run a and b share.
func commonPrefixLen(a, b []byte) int {
	n := min(len(a), len(b))
	i := 0
	for i < n && a[i] == b[i] {
		i++
	}
	return i
}

// anonConvPrefix marks synthetic session ids minted for clients that send no session identifier on the wire
// (deepseek-harness's pi-ai lane). Each conversation's first request gets one, and later requests that extend its
// message chain inherit it — so lineage and the cache-age anchor work without client cooperation.
const anonConvPrefix = "anon:"

// extractReplySignatures collects the non-empty thinking-block signatures the upstream returned in an Anthropic
// SSE response (signature_delta events; content_block_start only carries an empty signature). DSH replays those
// exact signatures inside its next request's assistant message, which lets lineage tell apart two identical
// conversation openings by whose reply the follow-up carries.
func extractReplySignatures(content []byte) []string {
	if len(content) == 0 {
		return nil
	}
	var out []string
	seen := make(map[string]bool)
	add := func(sig string) {
		if sig != "" && !seen[sig] {
			seen[sig] = true
			out = append(out, sig)
		}
	}
	for _, line := range bytes.Split(content, []byte("\n")) {
		l := bytes.TrimSpace(line)
		if !bytes.HasPrefix(l, []byte("data:")) {
			continue
		}
		payload := bytes.TrimSpace(l[len("data:"):])
		if !bytes.Contains(payload, []byte(`"signature"`)) {
			continue
		}
		var ev struct {
			Delta *struct {
				Signature string `json:"signature"`
			} `json:"delta"`
			ContentBlock *struct {
				Signature string `json:"signature"`
			} `json:"content_block"`
		}
		if json.Unmarshal(payload, &ev) != nil {
			continue
		}
		if ev.Delta != nil {
			add(ev.Delta.Signature)
		}
		if ev.ContentBlock != nil {
			add(ev.ContentBlock.Signature)
		}
	}
	return out
}

// assistantElementSignatures returns the thinking-block signatures of one request message element when it is an
// assistant message with content blocks; any other shape (user element, string content) returns nil.
func assistantElementSignatures(elem []byte) []string {
	var msg struct {
		Role    string          `json:"role"`
		Content json.RawMessage `json:"content"`
	}
	if json.Unmarshal(elem, &msg) != nil || msg.Role != "assistant" {
		return nil
	}
	var blocks []struct {
		Signature string `json:"signature"`
	}
	if json.Unmarshal(msg.Content, &blocks) != nil {
		return nil
	}
	var out []string
	for _, b := range blocks {
		if b.Signature != "" {
			out = append(out, b.Signature)
		}
	}
	return out
}

// replySignatures returns the upstream thinking signatures of this flight's response; used while the flight is
// still in the active registry (archived flights carry the same list as FinishedFlight.ReplySigs).
func (f *Flight) replySignatures() []string {
	full := f.SnapshotFullContent()
	if len(full) == 0 {
		full = f.SnapshotContent()
	}
	return extractReplySignatures(full)
}

// findLineageMatch resolves a request's parent flight among the earlier flights (active registry + finished ring)
// whose session id the accept callback admits, by a two-part chain score: (1) the count of leading byte-identical
// elements (must be ≥1 — sharing only the JSON shape or the session id links nothing, which is what keeps
// sub-agent branches and /clear restarts parentless); (2) when the first difference is exactly the candidate's own
// last element — the client grew that message's content array interiorly between turns — the common byte-prefix
// length of the two tails. Longer full prefix wins, then longer tail, then a fully contained candidate beats a
// merely prefix-sharing one (a rewind links to the forked-from state, not the abandoned branch tip), and ties
// break to the newest id. Returns the parent id and its session id (0, "" = no parent).
func findLineageMatch(id uint64, elems [][]byte, hashes []uint64, accept func(cid string, fid uint64) bool) (uint64, string) {
	var best uint64
	bestConv := ""
	bestFull, bestTail := 0, 0
	bestContained := false
	consider := func(cid string, fid uint64, cand []uint64, candTail []byte) {
		if fid >= id || len(cand) == 0 || !accept(cid, fid) {
			return
		}
		full := 0
		for full < len(cand) && full < len(hashes) && cand[full] == hashes[full] {
			full++
		}
		if full < 1 {
			return
		}
		contained := full == len(cand)
		tail := 0
		if !contained && full == len(cand)-1 && full < len(elems) && len(candTail) > 0 {
			tail = commonPrefixLen(candTail, elems[full])
		}
		if full > bestFull ||
			(full == bestFull && tail > bestTail) ||
			(full == bestFull && tail == bestTail && contained && !bestContained) ||
			(full == bestFull && tail == bestTail && contained == bestContained && fid > best) {
			best, bestConv, bestFull, bestTail, bestContained = fid, cid, full, tail, contained
		}
	}
	for _, f := range Flights.Snapshot() {
		consider(f.ConvID, f.ID, f.MsgHashes, f.msgTail)
	}
	FinishedMu.Lock()
	for i := range Finished {
		consider(Finished[i].ConvID, Finished[i].ID, Finished[i].MsgHashes, Finished[i].msgTail)
	}
	FinishedMu.Unlock()
	return best, bestConv
}

// findLineageParent is findLineageMatch for an explicit client session id.
func findLineageParent(convID string, id uint64, elems [][]byte, hashes []uint64) uint64 {
	best, _ := findLineageMatch(id, elems, hashes, func(cid string, _ uint64) bool { return cid == convID })
	return best
}

// findAnonymousParent resolves the parent of a session-less request inside the anonymous namespace. Unlike the
// explicit-session search, it demands a strict prefix extension: an anonymous candidate qualifies only when its
// whole message array is contained in the new request and the new request is longer. That rejects a new
// conversation that merely shares an opening ("hello") or a static preamble with an older one. Candidates whose
// prefixes are identical (two conversations with the very same opening) are separated by the assistant message
// that follows the shared prefix: DSH replays the parent's thinking-block signature there, so the candidate whose
// response carried that signature wins; remaining ties go to the newest id.
func findAnonymousParent(id uint64, elems [][]byte, hashes []uint64) (uint64, string) {
	type anonCand struct {
		fid    uint64
		cid    string
		sigs   []string
		active *Flight
	}
	bestLen := 0
	var ties []anonCand
	consider := func(cid string, fid uint64, cand []uint64, sigs []string, active *Flight) {
		if !strings.HasPrefix(cid, anonConvPrefix) || fid >= id || len(cand) == 0 || len(cand) >= len(hashes) {
			return
		}
		for i := range cand {
			if cand[i] != hashes[i] {
				return
			}
		}
		if len(cand) > bestLen {
			bestLen = len(cand)
			ties = ties[:0]
		}
		if len(cand) == bestLen {
			ties = append(ties, anonCand{fid: fid, cid: cid, sigs: sigs, active: active})
		}
	}
	for _, f := range Flights.Snapshot() {
		consider(f.ConvID, f.ID, f.MsgHashes, nil, f)
	}
	FinishedMu.Lock()
	for i := range Finished {
		consider(Finished[i].ConvID, Finished[i].ID, Finished[i].MsgHashes, Finished[i].ReplySigs, nil)
	}
	FinishedMu.Unlock()
	if len(ties) == 0 {
		return 0, ""
	}
	if len(ties) > 1 && bestLen < len(elems) {
		if want := assistantElementSignatures(elems[bestLen]); len(want) > 0 {
			wantSet := make(map[string]bool, len(want))
			for _, s := range want {
				wantSet[s] = true
			}
			var matched []anonCand
			for _, c := range ties {
				sigs := c.sigs
				if c.active != nil {
					sigs = c.active.replySignatures()
				}
				for _, s := range sigs {
					if wantSet[s] {
						matched = append(matched, c)
						break
					}
				}
			}
			if len(matched) > 0 {
				ties = matched
			}
		}
	}
	best := ties[0]
	for _, c := range ties[1:] {
		if c.fid > best.fid {
			best = c
		}
	}
	return best.fid, best.cid
}

// computeLineage fills a flight's message-hash chain, tail copy, and parent link at request receipt (the handler
// calls it right after convID is settled, on the body the lineage should reflect). Requests without a session
// identifier or a message array stay parentless; the web then shows a bare #N. With allowAnonymous, requests that
// carry no session identifier still link by content within the anonymous namespace: the first request of a
// conversation mints an id ("anon:<flight id>") that later prefix-sharing requests inherit.
func computeLineage(f *Flight, body []byte, allowAnonymous bool) {
	elems, hashes := hashLineage(body)
	f.MsgHashes = hashes
	if len(elems) > 0 {
		tail := elems[len(elems)-1]
		if len(tail) > lineageTailCap {
			tail = tail[:lineageTailCap]
		}
		f.msgTail = bytes.Clone(tail) // Clone: the flight outlives the parsed body; don't pin the whole element backing.
	}
	if len(hashes) == 0 {
		return
	}
	if f.ConvID != "" {
		f.LastFlight = findLineageParent(f.ConvID, f.ID, elems, hashes)
		return
	}
	if !allowAnonymous {
		return
	}
	parent, parentConv := findAnonymousParent(f.ID, elems, hashes)
	if parent != 0 && parentConv != "" {
		f.LastFlight = parent
		f.ConvID = parentConv
		return
	}
	f.ConvID = fmt.Sprintf("%s%d", anonConvPrefix, f.ID)
}

// ComputeLineage links a request that carries its own session identifier (or none: such requests stay parentless).
func ComputeLineage(f *Flight, body []byte) {
	computeLineage(f, body, false)
}

// ComputeAnonymousLineage is ComputeLineage plus the content-inferred anonymous session for clients that send no
// session identifier on the wire (deepseek-harness): a conversation's first request mints the id, and a later turn
// inherits it when its message array is a strict extension of that conversation's chain, giving them the same
// lineage tag and cache-age anchor without touching the client.
func ComputeAnonymousLineage(f *Flight, body []byte) {
	computeLineage(f, body, true)
}
