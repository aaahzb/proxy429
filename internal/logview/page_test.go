package logview

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestFlightInfoLastJSON(t *testing.T) {
	b, _ := json.Marshal(flightInfo{ID: 80, Last: 73})
	if !strings.Contains(string(b), `"last":73`) {
		t.Errorf("flightInfo 应携带 last 字段：%s", b)
	}
	b2, _ := json.Marshal(flightInfo{ID: 80})
	if strings.Contains(string(b2), "last") {
		t.Errorf("无父流应省略 last 字段：%s", b2)
	}
}

func TestFlightInfoCompactionJSON(t *testing.T) {
	b, _ := json.Marshal(flightInfo{ID: 80, Compaction: true})
	if !strings.Contains(string(b), `"compaction":true`) {
		t.Errorf("flightInfo 应携带 compaction 字段：%s", b)
	}
	b2, _ := json.Marshal(flightInfo{ID: 80})
	if strings.Contains(string(b2), "compaction") {
		t.Errorf("非压缩流应省略 compaction 字段：%s", b2)
	}
}

func TestFlightInfoTitleRefreshJSON(t *testing.T) {
	b, _ := json.Marshal(flightInfo{ID: 80, TitleRefresh: true})
	if !strings.Contains(string(b), `"titleRefresh":true`) {
		t.Errorf("flightInfo 应携带 titleRefresh 字段：%s", b)
	}
	b2, _ := json.Marshal(flightInfo{ID: 80})
	if strings.Contains(string(b2), "titleRefresh") {
		t.Errorf("普通流应省略 titleRefresh 字段：%s", b2)
	}
}

// TestTitleRefreshConsoleBadge pins the [Title] badge wiring: modelCell (shared by the in-flight and
// finished tables) renders it from f.titleRefresh ahead of the model name.
func TestTitleRefreshConsoleBadge(t *testing.T) {
	if !strings.Contains(logViewerHTML, `if(f.titleRefresh) model = '<span style="color:#c586c0">[Title]</span>' + model;`) {
		t.Error("modelCell should render the purple [Title] badge from f.titleRefresh ahead of the model name")
	}
	if !strings.Contains(logViewerHTML, "f.titleRefresh") {
		t.Error("the page JS should read the titleRefresh field served by both flight lists")
	}
}

// TestStatusLampFixedSlot pins the toolbar row's fixed status slot: the lamp's label changes length
// (空闲 / 流式中 / 等待首字节), and without a locked width every label change shoved the config name,
// inputs and buttons sideways on each poll. The page measures the widest known label and locks the span,
// re-applies it on every poll, and only the disconnected branch drops the lock so its longer warning shows
// in full.
func TestStatusLampFixedSlot(t *testing.T) {
	for _, want := range []string{
		`#status { display:inline-block; white-space:nowrap; overflow:hidden; text-overflow:ellipsis; vertical-align:bottom; }`,
		`for (const t of ['⚪ 连接中','🟢 流式中','🟡 等待首字节','⚪ 空闲'])`,
		`stEl.style.width = statusSlot;`,
	} {
		if !strings.Contains(logViewerHTML, want) {
			t.Errorf("status lamp is missing its fixed-width wiring: %q", want)
		}
	}
	// The poll must re-apply the slot (a label swap alone would keep the style, but an explicit re-assert
	// also restores it after the disconnected branch cleared it).
	if n := strings.Count(logViewerHTML, `stEl.style.width = statusSlot;`); n < 2 {
		t.Errorf("poll and init should both apply the locked slot, found %d assignments", n)
	}
	if !strings.Contains(logViewerHTML, "stEl.style.width=''; // 断开提示更长：放弃定宽，完整显示") {
		t.Error("the disconnected branch must drop the fixed width so the warning is not clipped")
	}
}

func TestLogViewerLineageLastTag(t *testing.T) {
	// The web # column renders the parent tag compactly as #N<-M (HTML-escaped as &lt;- in innerHTML
	// contexts) and the JS reads the last field from both flight lists.
	if !strings.Contains(logViewerHTML, "&lt;-") {
		t.Error("页面缺少 <- 父流标记渲染")
	}
	if !strings.Contains(logViewerHTML, "f.last") {
		t.Error("页面 JS 未读取 last 字段")
	}
}

// TestTokensColumn pins the console's merged stream table: one token in/out column with the byte count
// inline in parentheses (the standalone bytes column is gone), and one header for the single table.
func TestTokensColumn(t *testing.T) {
	if n := strings.Count(logViewerHTML, "<th>token 入/出"); n != 1 {
		t.Errorf("the merged stream table should carry exactly one token in/out header, found %d", n)
	}
	if strings.Contains(logViewerHTML, "<th>字节</th>") {
		t.Error("the standalone bytes column is gone; its value now rides in the token cell")
	}
	if !strings.Contains(logViewerHTML, "apiCell(f.translated,f.think,f.thinkFrom,f.thinkTo);\n  cells += tokensCell(f.tokens, f.bytes);") {
		t.Error("rows should render the token cell (with bytes) right after the API cell")
	}
	if !strings.Contains(logViewerHTML, "' <span style=\"color:#777\">('+fmtBytes(bytes)+')</span>'") {
		t.Error("token cells should append the byte count in parentheses")
	}
	if !strings.Contains(logViewerHTML, "'<td>'+tok+size+'</td>'") {
		t.Error("token cells should render the bare value without brackets")
	}
	if strings.Contains(logViewerHTML, "'<td>['+tok+']</td>'") {
		t.Error("token cells should not wrap the value in brackets")
	}
	en := renderLogViewerEN(logViewerHTML)
	if n := strings.Count(en, "<th>token in/out"); n != 1 {
		t.Errorf("the English merged table should carry exactly one token in/out header, found %d", n)
	}
	if strings.Contains(en, "<th>token 入/出") {
		t.Error("Chinese token header leaked into the English console")
	}
	if !strings.Contains(en, "the parentheses carry that stream's byte count") {
		t.Error("English token header tooltip should explain the inline byte count")
	}
}

// TestMergedStreamTable pins the single-table design the status tab settled on:
//   - one table holds in-flight and finished streams (the two separate tables are gone)
//   - 11 columns, the same set the finished table carried: the status light folds into the # cell
//     instead of owning a column, so the merged table never has more columns than before
//   - 总时间 keeps its original position (between token 入/出 and 状态码) and doubles as the live
//     stopwatch for in-flight rows (current light age, plus the per-attempt wait while retrying)
//   - the 结束 column shows [在途] for in-flight rows and the finish time for finished ones
func TestMergedStreamTable(t *testing.T) {
	if strings.Contains(logViewerHTML, `id="finishedFlights"`) {
		t.Error("the separate finished-streams table should be gone; both states share one table")
	}
	for _, want := range []string{
		`<div id="streamsScroll"><table id="flights">`,
		`<div class="secHead">流 <span id="streamsCount"`,
		// The header order is the contract: #, model, API, token in/out, total, HTTP, then the tail.
		`<th>#</th><th>model</th><th>API<span class="thq"`,
		`</span></th><th>token 入/出<span class="thq"`,
		`</span></th><th>总时间<span class="thq"`,
		`</span></th><th>状态码</th><th>缓存命中</th><th>缓存年龄`,
		`<th>首字</th><th>tok/s</th><th>结束<span class="thq"`,
	} {
		if !strings.Contains(logViewerHTML, want) {
			t.Errorf("merged table is missing %q", want)
		}
	}
	// The light must live inside the # cell, in a fixed-width slot so the numbers align.
	if !strings.Contains(logViewerHTML, `var slot = '<span style="display:inline-block;width:16px">'`) {
		t.Error("the status light should ride inside the # cell in a fixed 16px slot")
	}
	// 总时间 carries only the total: the finished total, or the live elapsed total for in-flight rows.
	if !strings.Contains(logViewerHTML, "function timeCell(f){") {
		t.Error("the 总时间 column needs a single renderer")
	}
	if !strings.Contains(logViewerHTML, `return '<td>' + (f.total || '-') + '</td>';`) {
		t.Error("the 总时间 column must show only the total")
	}
	if strings.Contains(logViewerHTML, "fmtStageDur") {
		t.Error("the stage stopwatch must be gone from the table")
	}
	// The 结束 column carries the in-flight state: the current attempt number until a byte is returned, then [在途].
	for _, want := range []string{
		`if(f.bytes > 0){`,
		`cells += '<td><span style="color:#d7ba7d">[在途]</span></td>';`,
		`cells += '<td><span style="color:#d7ba7d">[尝试' + (f.attempt||1) + ']</span></td>';`,
	} {
		if !strings.Contains(logViewerHTML, want) {
			t.Errorf("the 结束 column's in-flight form is missing: %q", want)
		}
	}
	// The merged renderer sorts both sides by descending id so running streams stay on top.
	if !strings.Contains(logViewerHTML, "function renderStreams(live, done){") {
		t.Error("both lists should go through one renderer")
	}
	if n := strings.Count(logViewerHTML, "return b.id-a.id;"); n != 2 {
		t.Errorf("both lists should sort by descending id, found %d sorts", n)
	}
	// The row class drives the in-flight tint.
	if !strings.Contains(logViewerHTML, "#flights tr.inflight > td { background:#22292a; }") {
		t.Error("in-flight rows should carry a subtle tint")
	}
}

// TestSingleScrollRegion pins the "no outer frame scroll" rule the viewer settled on:
//   - the frame (#flightViewFrame) is a layout slot only: it clips, it never scrolls, and the
//     stream-number row is its sibling — so there is no "whole box" scrollbar containing the header
//   - single-stream mode scrolls the content element itself (#flightView)
//   - multi-stream mode scrolls each pane's content (.cellPre) while the pane header stays outside it
//   - the status pane never scrolls the page: its height is the viewport minus the tab bar and it clips
func TestSingleScrollRegion(t *testing.T) {
	for _, want := range []string{
		// Frame: clip only, no scroll container semantics.
		`#flightViewFrame { flex:1 1 auto; min-height:0; overflow:hidden; display:flex; flex-direction:column; background:#1e1e1e; border:1px solid #333; padding:8px; }`,
		`<div id="flightViewFrame"><div id="flightView"></div></div>`,
		// Content carries the only bar in single mode.
		`#flightView { flex:1 1 auto; min-height:0; overflow:auto; }`,
		`#flightView.gridMode { display:grid; gap:4px; grid-template-rows:100%; overflow:hidden; white-space:normal; word-break:normal; }`,
		`#flightView.gridMode > div { display:flex; flex-direction:column; min-height:0; overflow:hidden; }`,
		`#flightView.gridMode .cellPre { flex:1 1 auto; min-height:0; overflow:auto;`,
		`#pane-status.active { display:flex; flex-direction:column; min-height:0; overflow:hidden; }`,
		`const paneH = Math.max(0, window.innerHeight - bar.getBoundingClientRect().height);`,
	} {
		if !strings.Contains(logViewerHTML, want) {
			t.Errorf("single-scroll-region rule is missing: %q", want)
		}
	}
	// The pane header must be the scroller's sibling, not inside it: that is what keeps the stream
	// number fixed while the content scrolls.
	if !strings.Contains(logViewerHTML, `flex:0 0 auto">流 #'+f.id+lastTag(f)+' '+(f.model||'')+'</div><pre class="cellPre">`) {
		t.Error("the pane's stream-number row must sit outside the scrolling .cellPre")
	}
	// The old fixed cap is what made the outer box scroll on top of each cell's own bar.
	if strings.Contains(logViewerHTML, "max-height:240px;overflow:auto") {
		t.Error("preview cells must not carry a fixed max-height: it forced the outer viewer to scroll as well")
	}
	// Every mode switch clears the grid class, otherwise a later single stream would inherit
	// overflow:hidden and lose its scrollbar entirely.
	if n := strings.Count(logViewerHTML, "classList.remove('gridMode')"); n < 3 {
		t.Errorf("every viewer mode switch should clear gridMode, found %d", n)
	}
	if !strings.Contains(logViewerHTML, "fv.classList.add('gridMode');") {
		t.Error("the multi-stream preview should enter gridMode")
	}
}

func TestCompactionConsoleBadge(t *testing.T) {
	if !strings.Contains(logViewerHTML, "f.compaction") || !strings.Contains(logViewerHTML, "f.compactSavePct") {
		t.Error("model cell should render the [Compact] badge from f.compaction and fold in the reduction percent from f.compactSavePct")
	}
	if !strings.Contains(logViewerHTML, `(f.compactSave?' title="'+escAttr(f.compactSave)+'"':'')`) {
		t.Error("the compact result should live in the badge's hover title, attribute-escaped")
	}
	if strings.Contains(logViewerHTML, `title="'+esc(f.compactSave)`) {
		t.Error("the badge's title attribute must not use text-only esc (quotes would break out)")
	}
	if !strings.Contains(logViewerHTML, `if(f.compaction) model = '<span style="color:#ce9178"'`) {
		t.Error("the [Compact] badge should stay ahead of the model name")
	}
	// The level moved into the model string's [level] slot (ModelDisplay), so neither the old badge suffix
	// nor a trailing [result] tag may come back.
	if strings.Contains(logViewerHTML, "[Compact-") {
		t.Error("the [Compact] badge should no longer carry the compactEffort level")
	}
	if strings.Contains(logViewerHTML, `esc(f.compactSave)+']</span>'`) {
		t.Error("finished rows should no longer append the compact result after the model name")
	}
	if strings.Contains(logViewerHTML, "f.compactEffort") {
		t.Error("the page should no longer read the removed compactEffort JSON field")
	}
	en := renderLogViewerEN(logViewerHTML)
	if !strings.Contains(en, "Context-compaction badge") {
		t.Error("English console doc should describe the [Compact] badge")
	}
	if strings.Contains(en, "上下文压缩标记") {
		t.Error("Chinese compaction doc leaked into the English console")
	}
}

func TestConfigErrorBanner(t *testing.T) {
	// The banner is the visible half of degraded startup: without it the user sits on a console that forwards nothing
	// and has no idea why. It must exist, be driven by the status payload, and offer the jump to the Config tab.
	for _, want := range []string{`id="cfgErrorNote"`, `id="cfgErrorText"`, `d.configError`, `openConfigTab()`, `去配置页修复`} {
		if !strings.Contains(logViewerHTML, want) {
			t.Errorf("console page missing %q", want)
		}
	}
	en := renderLogViewerEN(logViewerHTML)
	for _, want := range []string{`Config not in effect`, `Fix on the Config tab`} {
		if !strings.Contains(en, want) {
			t.Errorf("English console missing %q", want)
		}
	}
	if strings.Contains(en, `>去配置页修复</button>`) {
		t.Error("Chinese banner button leaked into the English console")
	}
}

func TestSearchGuardConsoleBadge(t *testing.T) {
	if !strings.Contains(logViewerHTML, `[空搜]`) || !strings.Contains(logViewerHTML, `f.searchGuard`) {
		t.Error("Chinese finished-status cell should contain the red [空搜] badge driven by f.searchGuard")
	}
	en := renderLogViewerEN(logViewerHTML)
	if !strings.Contains(en, `[empty-search]`) {
		t.Error("English console should translate the badge to [empty-search]")
	}
	if strings.Contains(en, `[空搜]`) {
		t.Error("Chinese empty-search badge leaked into the English console")
	}
}
