package translate

// dsml.go recovers tool calls that Anthropic-compatible upstreams leak as DSML text.
//
// DeepSeek's chat template renders tool calls as a DSML envelope. When a gateway fails to parse
// that envelope back into tool_use blocks, it arrives as an ordinary text block:
//
//	<｜｜DSML｜｜ calls>
//	<｜｜DSML｜｜ invoke name="exec_command">
//	<｜｜DSML｜｜ parameter name="cmd" string="true">...</｜｜DSML｜｜ parameter>
//	</｜｜DSML｜｜ invoke>
//	</｜｜DSML｜｜ calls>
//
// Official V3.2/V4 templates use <｜DSML｜tool_calls> with one pipe per side; deployed gateways
// transpose pipe counts and spaces, so the marker grammar below accepts both shapes. Without
// recovery the client renders the markup as prose and never executes the tool.

import (
	"encoding/json"
	"fmt"
	"regexp"
	"strings"
	"unicode"
)

type dsmlCall struct {
	Name string
	Args map[string]interface{}
}

type dsmlEventKind int

const (
	dsmlTextEvent dsmlEventKind = iota
	dsmlCallEvent
)

type dsmlEvent struct {
	kind dsmlEventKind
	text string
	call dsmlCall
}

// dsmlSpace allows the fullwidth space some templates emit.
const dsmlSpace = `[ \t\r\n\x{3000}]*`

// dsmlMarker is the protocol prefix shared by every DSML tag: < + pipes + DSML + pipes + spaces.
const dsmlMarker = `[<＜]` + dsmlSpace + `[|｜]{1,4}` + dsmlSpace + `DSML` + dsmlSpace + `[|｜]{1,4}` + dsmlSpace

var (
	dsmlWrapperOpenRE  = regexp.MustCompile(`(?i)` + dsmlMarker + `(?:tool_calls|function_calls|calls)` + dsmlSpace + `[>＞]`)
	dsmlWrapperCloseRE = regexp.MustCompile(`(?i)</` + dsmlSpace + `[|｜]{1,4}` + dsmlSpace + `DSML` + dsmlSpace + `[|｜]{1,4}` + dsmlSpace + `(?:tool_calls|function_calls|calls)` + dsmlSpace + `[>＞]`)
	dsmlInvokeOpenRE   = regexp.MustCompile(`(?i)` + dsmlMarker + `invoke\b([^>＞]*)[>＞]`)
	dsmlInvokeCloseRE  = regexp.MustCompile(`(?i)</` + dsmlSpace + `[|｜]{1,4}` + dsmlSpace + `DSML` + dsmlSpace + `[|｜]{1,4}` + dsmlSpace + `invoke` + dsmlSpace + `[>＞]`)
	dsmlParamOpenRE    = regexp.MustCompile(`(?i)` + dsmlMarker + `parameter\b([^>＞]*)[>＞]`)
	dsmlParamCloseRE   = regexp.MustCompile(`(?i)</` + dsmlSpace + `[|｜]{1,4}` + dsmlSpace + `DSML` + dsmlSpace + `[|｜]{1,4}` + dsmlSpace + `parameter` + dsmlSpace + `[>＞]`)
	dsmlNameAttrRE     = regexp.MustCompile(`(?i)\bname` + dsmlSpace + `=` + dsmlSpace + `["“”']([^"“”']*)["“”']`)
	dsmlStringAttrRE   = regexp.MustCompile(`(?i)\bstring` + dsmlSpace + `=` + dsmlSpace + `["“”']?(true|false)`)
)

// dsmlScanner splits a text stream into prose and completed DSML tool calls. feed() may hold a
// tail that could still grow into a marker; only complete envelopes become calls. flush() closes
// the block: complete invokes inside a truncated envelope are recovered, the rest is dropped.
type dsmlScanner struct {
	buf   string
	inEnv bool
}

func newDSMLScanner() *dsmlScanner { return &dsmlScanner{} }

// dsmlRecoveryEnabled gates recovery on the request actually having declared tools: a title or
// prose request must never turn a DSML example into an executable call. A nil registry (direct
// translator calls in tests and passthrough paths) keeps recovery on.
func dsmlRecoveryEnabled(reg *toolRegistry) bool {
	return reg == nil || len(reg.specs) > 0
}

func (d *dsmlScanner) feed(s string) []dsmlEvent {
	if s == "" {
		return nil
	}
	d.buf += s
	var evs []dsmlEvent
	for {
		if d.inEnv {
			loc := dsmlWrapperCloseRE.FindStringIndex(d.buf)
			if loc == nil {
				return evs
			}
			evs = append(evs, dsmlCallsFromEnvelope(d.buf[:loc[0]])...)
			d.buf = d.buf[loc[1]:]
			d.inEnv = false
			continue
		}
		open := dsmlWrapperOpenRE.FindStringIndex(d.buf)
		hold := -1
		if open != nil {
			hold = open[0]
		} else {
			hold = dsmlPartialMarkerIndex(d.buf)
		}
		if hold < 0 {
			hold = len(d.buf)
		}
		if hold > 0 {
			evs = append(evs, dsmlEvent{kind: dsmlTextEvent, text: d.buf[:hold]})
			d.buf = d.buf[hold:]
		}
		if open == nil {
			return evs
		}
		d.buf = d.buf[open[1]-open[0]:]
		d.inEnv = true
	}
}

func (d *dsmlScanner) flush() []dsmlEvent {
	if d.buf == "" {
		return nil
	}
	var evs []dsmlEvent
	if d.inEnv {
		evs = append(evs, dsmlCallsFromEnvelope(d.buf)...)
		d.buf = ""
		d.inEnv = false
		return evs
	}
	if i := dsmlPartialMarkerIndex(d.buf); i >= 0 && dsmlLooksLikeMarker(d.buf[i:]) {
		d.buf = d.buf[:i]
	}
	if d.buf != "" {
		evs = append(evs, dsmlEvent{kind: dsmlTextEvent, text: d.buf})
		d.buf = ""
	}
	return evs
}

// splitDSMLText runs a complete text block through the scanner.
func splitDSMLText(text string) []dsmlEvent {
	sc := newDSMLScanner()
	evs := sc.feed(text)
	return append(evs, sc.flush()...)
}

// dsmlPartialMarkerIndex returns the byte offset where a marker may start and still grow, or -1.
// Only the last angle bracket can open a marker, so earlier prose never blocks emission.
func dsmlPartialMarkerIndex(s string) int {
	last := -1
	for i, r := range s {
		if r == '<' || r == '＜' {
			last = i
		}
	}
	if last >= 0 && isDSMLMarkerPrefix(s[last:]) {
		return last
	}
	return -1
}

func isDSMLMarkerPrefix(s string) bool {
	rs := []rune(s)
	if len(rs) == 0 || (rs[0] != '<' && rs[0] != '＜') {
		return false
	}
	i := 1
	for i < len(rs) && isDSMLPipe(rs[i]) {
		i++
	}
	for _, c := range "DSML" {
		if i >= len(rs) {
			return true
		}
		if unicode.ToUpper(rs[i]) != c {
			return false
		}
		i++
	}
	for i < len(rs) && isDSMLPipe(rs[i]) {
		i++
	}
	for i < len(rs) && unicode.IsSpace(rs[i]) {
		i++
	}
	rest := strings.ToLower(string(rs[i:]))
	if strings.ContainsAny(rest, ">＞") {
		return false
	}
	for _, tag := range []string{"tool_calls", "function_calls", "calls", "invoke", "parameter"} {
		if strings.HasPrefix(tag, rest) {
			return true
		}
	}
	return false
}

func isDSMLPipe(r rune) bool { return r == '|' || r == '｜' }

// dsmlLooksLikeMarker reports whether a held tail is clearly a truncated protocol marker
// (at least one pipe and the complete DSML word) rather than prose ending in "<".
func dsmlLooksLikeMarker(s string) bool {
	rs := []rune(s)
	if len(rs) == 0 || (rs[0] != '<' && rs[0] != '＜') {
		return false
	}
	i := 1
	pipes := 0
	for i < len(rs) && isDSMLPipe(rs[i]) {
		i++
		pipes++
	}
	if pipes == 0 {
		return false
	}
	for _, c := range "DSML" {
		if i >= len(rs) || unicode.ToUpper(rs[i]) != c {
			return false
		}
		i++
	}
	return true
}

// dsmlCallsFromEnvelope extracts every complete invoke from one wrapper's inner text.
func dsmlCallsFromEnvelope(inner string) []dsmlEvent {
	var evs []dsmlEvent
	pos := 0
	for pos < len(inner) {
		loc := dsmlInvokeOpenRE.FindStringSubmatchIndex(inner[pos:])
		if loc == nil {
			break
		}
		attrs := inner[pos+loc[2] : pos+loc[3]]
		name := dsmlAttr(dsmlNameAttrRE, attrs)
		bodyStart := pos + loc[1]
		closeLoc := dsmlInvokeCloseRE.FindStringIndex(inner[bodyStart:])
		if closeLoc == nil {
			// A truncated invoke can't be trusted with arguments: drop it rather than executing a
			// half-written command. Complete siblings earlier in the envelope are still recovered.
			break
		}
		body := inner[bodyStart : bodyStart+closeLoc[0]]
		next := bodyStart + closeLoc[1]
		if name != "" {
			evs = append(evs, dsmlEvent{kind: dsmlCallEvent, call: dsmlCall{Name: name, Args: dsmlArgs(body)}})
		}
		pos = next
	}
	return evs
}

func dsmlArgs(body string) map[string]interface{} {
	args := map[string]interface{}{}
	pos := 0
	for pos < len(body) {
		loc := dsmlParamOpenRE.FindStringSubmatchIndex(body[pos:])
		if loc == nil {
			break
		}
		attrs := body[pos+loc[2] : pos+loc[3]]
		name := dsmlAttr(dsmlNameAttrRE, attrs)
		raw := strings.EqualFold(dsmlAttr(dsmlStringAttrRE, attrs), "true")
		valueStart := pos + loc[1]
		closeLoc := dsmlParamCloseRE.FindStringIndex(body[valueStart:])
		value := body[valueStart:]
		next := len(body)
		if closeLoc != nil {
			value = body[valueStart : valueStart+closeLoc[0]]
			next = valueStart + closeLoc[1]
		}
		if name != "" {
			args[name] = dsmlDecodeValue(value, raw)
		}
		if closeLoc == nil {
			break
		}
		pos = next
	}
	return args
}

func dsmlAttr(re *regexp.Regexp, attrs string) string {
	if m := re.FindStringSubmatch(attrs); m != nil {
		return m[1]
	}
	return ""
}

// dsmlDecodeValue keeps string="true" values verbatim and parses everything else as JSON,
// falling back to the raw text when the gateway wrote invalid JSON.
func dsmlDecodeValue(value string, raw bool) interface{} {
	if raw {
		return value
	}
	var v interface{}
	if err := json.Unmarshal([]byte(strings.TrimSpace(value)), &v); err == nil {
		return v
	}
	return value
}

type dsmlToolCallItem struct {
	callID string
	itemID string
	args   string
	item   map[string]interface{}
}

func buildDSMLToolCallItem(reg *toolRegistry, responseID string, seq int, call dsmlCall) dsmlToolCallItem {
	callID := fmt.Sprintf("call_p429_%s_%d", strings.TrimPrefix(responseID, "resp_"), seq)
	args := canonicalJSON(call.Args)
	if args == "" {
		args = "{}"
	}
	itemID := toolCallItemID(reg, callID, call.Name)
	return dsmlToolCallItem{
		callID: callID,
		itemID: itemID,
		args:   args,
		item:   toolCallItemFromRegistry(reg, itemID, "completed", callID, call.Name, args),
	}
}
