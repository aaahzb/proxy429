package logview

import (
	"sort"
	"strings"
)

// ---- Console English version ----
// logViewerHTML is the Chinese master page; renderLogViewerEN swaps the HTML static copy and
// JS-built UI strings to English per the mapping table; alert/confirm/prompt are translated by the page-footer i18n script.
// When adding page copy, both the Chinese and English sides must be updated; TestRenderLogViewerENNoChinese is the leak-proof backstop.
const logViewerHTML = `<!DOCTYPE html>
<html lang="zh">
<head>
<meta charset="utf-8">
<title>Proxy429 控制台</title>
<style>
  * { box-sizing: border-box; }
  body { margin:0; background:#1e1e1e; color:#d4d4d4; font-family:Menlo,Consolas,"Courier New",monospace; font-size:12px; }
  #bar { position:sticky; top:0; z-index:2; background:#252526; border-bottom:1px solid #333; display:flex; gap:0; align-items:stretch; }
  .tab { padding:8px 16px; color:#9a9a9a; cursor:pointer; border-right:1px solid #333; }
  .tab.active { color:#d4d4d4; background:#1e1e1e; border-bottom:2px solid #4ec9b0; }
  #hint { margin-left:auto; align-self:center; padding:0 12px; color:#6a6a6a; }
  .pane { display:none; padding:10px 14px; }
  .pane.active { display:block; }
  /* 状态页两段常驻：输出查看固定在表格上方（永远占位，未选中时给提示），
     流表格吃掉剩余全部高度并在内部滚动。整页锁一屏并且不许整页滚动——页面自己再出一根滚动条
     就是第二根，所以面板固定为 viewport 高度、overflow 裁掉，所有滚动都交给各区域自己。
     窗口过矮时各区域先压缩（查看区最低 110px、表格最低 100px）。 */
  #pane-status.active { display:flex; flex-direction:column; min-height:0; overflow:hidden; }
  #pane-status.active > * { flex:0 0 auto; }
  #pane-status.active > #streamsBox { flex:1 1 auto; }
  .secHead { line-height:20px; min-height:20px; white-space:nowrap; overflow:hidden; text-overflow:ellipsis; }
  #viewerBox { display:flex; flex-direction:column; flex:0 0 auto; height:calc(38px + var(--viewerH, 200px)); margin-bottom:8px; min-height:110px; }
  /* 工具栏式标题行：里面的按钮是 32px 高，行高固定 38px（32 + 6px 下间距），内容框因此与按钮留出间隔。
     min-height 就取 38px，所以「选中某条流」（按钮出现）与「未选中」（按钮隐藏）两种状态下高度完全一样，
     下方内容既不会贴住按钮，也不会随选中/取消跳 4px。窗口太窄时按钮换行，该行会变高、内容区相应变矮，
     但查看区总高不变，所以下面的流表格依然不动。 */
  #flightViewHead { display:flex; align-items:center; flex-wrap:wrap; gap:2px 4px; min-height:38px; padding:0 0 6px; overflow:visible; }
  /* 外框只是布局槽位：边框和内边距在这里，但它自己永远不滚动（overflow:hidden）。
     这里没有「整个框滚动」这个概念——滚动只发生在内容上：单流时是 #flightView，
     多流时是每一格里的 .cellPre。流号那一行（单流在 #flightViewHead，多流在每格顶部）
     始终是滚动区的兄弟节点，永远不会被滚走。 */
  #flightViewFrame { flex:1 1 auto; min-height:0; overflow:hidden; display:flex; flex-direction:column; background:#1e1e1e; border:1px solid #333; padding:8px; }
  /* 单流模式：内容本身就是滚动区，一根滚动条长在内容上，不长在外框上。 */
  #flightView { flex:1 1 auto; min-height:0; overflow:auto; }
  /* 多流预览：同样没有外框滚动条；每格自己滚一根，格子的流号行固定在格子顶部。 */
  #flightView.gridMode { display:grid; gap:4px; grid-template-rows:100%; overflow:hidden; white-space:normal; word-break:normal; }
  #flightView.gridMode > div { display:flex; flex-direction:column; min-height:0; overflow:hidden; }
  #flightView.gridMode .cellPre { flex:1 1 auto; min-height:0; overflow:auto; margin:0; background:#1a1a1a; border:1px solid #333; padding:6px; white-space:pre-wrap; word-break:break-all; font:inherit; }
  #streamsBox { display:flex; flex-direction:column; flex:1 1 auto; min-height:100px; }
  #streamsScroll { flex:1 1 auto; min-height:0; overflow:auto; }
  #flights thead th { position:sticky; top:0; background:#1e1e1e; z-index:1; }
  #flightView .ss-placeholder { color:#777; }
  #flights tr.inflight > td { background:#22292a; }
  #flights tr.inflight:hover > td { background:#283132; }
  #flights .numlink { cursor:pointer; }
  #flights .numlink:hover { text-decoration:underline; }
  .st { font-weight:bold; }
  #status { display:inline-block; white-space:nowrap; overflow:hidden; text-overflow:ellipsis; vertical-align:bottom; }
  .idle { color:#969696; } .wait { color:#d9b34a; } .active { color:#4ec9b0; } .dead { color:#c75; }
  .cards { display:flex; flex-wrap:wrap; gap:8px; margin-bottom:12px; }
  .card { background:#252526; border:1px solid #333; border-radius:4px; padding:8px 12px; min-width:96px; }
  .card .k { color:#9a9a9a; font-size:11px; }
  .card .v { color:#d4d4d4; font-size:16px; margin-top:2px; }
  table { border-collapse:collapse; width:100%; }
  th,td { text-align:left; padding:4px 8px; border-bottom:1px solid #2a2a2a; }
  th { color:#9a9a9a; font-weight:normal; }
  .thq { display:inline-block; width:13px; height:13px; line-height:12px; margin-left:3px; border:1px solid #6a6a6a; border-radius:50%; color:#9a9a9a; font-size:10px; text-align:center; cursor:help; vertical-align:1px; }
  #log { white-space:pre-wrap; word-break:break-word; line-height:1.45; }
  #cfg { width:100%; min-height:60vh; background:#1e1e1e; color:#d4d4d4; border:1px solid #333; border-radius:4px; padding:8px; font:inherit; }
  #setupBox { margin-top:14px; border-top:1px solid #2a2a2a; padding-top:10px; }
  #setupClient { background:#1e1e1e; color:#d4d4d4; border:1px solid #333; border-radius:3px; padding:4px 6px; font:inherit; }
  #codexBox, #grokBox, #claudeBox { margin-top:10px; }
  #codexBox .t, #grokBox .t, #claudeBox .t { color:#9a9a9a; margin-bottom:6px; }
  #codexBox .dim, #grokBox .dim, #claudeBox .dim { color:#777; font-size:12px; margin-top:4px; }
  #codexGen .cmdRow, #grokGen .cmdRow, #claudeGen .cmdRow { display:flex; align-items:center; gap:6px; margin:4px 0; }
  #codexGen .cmdRow .os, #grokGen .cmdRow .os, #claudeGen .cmdRow .os { flex:none; width:165px; color:#9a9a9a; font-size:12px; }
  #codexGen .cmdRow code, #grokGen .cmdRow code, #claudeGen .cmdRow code { flex:1; min-width:0; background:#181818; color:#8ec88e; border:1px solid #333; border-radius:4px; padding:6px 8px; font:12px/1.4 Consolas,monospace; white-space:nowrap; overflow-x:auto; }
  #codexEnable, #grokEnable { background:#2a2410; border:1px solid #6b5d1f; border-radius:4px; padding:8px 10px; margin-bottom:8px; color:#d8c27a; }
  #codexEnable .dim, #grokEnable .dim { color:#9a8a55; font-size:12px; margin-top:4px; }
  #codexGen.off, #grokGen.off, #claudeGen.off { opacity:.35; pointer-events:none; }
  details.setupHelp { margin-top:6px; }
  details.setupHelp summary { cursor:pointer; color:#777; font-size:12px; }
  button { background:#264f78; color:#d4d4d4; border:1px solid #3a6ea5; border-radius:3px; padding:5px 12px; cursor:pointer; font:inherit; }
  button:hover { background:#2f6090; }
  button.ghost { background:#333; border-color:#444; }
  button.ghost:disabled { opacity:0.4; cursor:not-allowed; }
  button.danger { background:#5a2a2a; border-color:#7a3a3a; color:#ffb0b0; }
  button.danger:hover { background:#6a3a3a; }
  #cfgMsg { margin-left:10px; }
  .ok { color:#4ec9b0; } .err { color:#c75; }
  #cfgPath { color:#6a6a6a; margin-bottom:8px; }
  /* 解析视图内容块样式 */
  .ss-think { color:#9a9a9a; font-style:italic; white-space:pre-wrap; word-break:break-all; }
  .ss-tool { margin:4px 0; padding:4px 6px; background:#2a2a2a; border-left:3px solid #4ec9b0; white-space:pre-wrap; word-break:break-all; }
  .ss-tool b { color:#4ec9b0; }
  .ss-tool code { color:#9cdcfe; white-space:pre-wrap; word-break:break-all; }
  .ss-search { margin:4px 0; padding:4px 6px; background:#2a2515; border-left:3px solid #dcdcaa; white-space:pre-wrap; word-break:break-all; }
  .ss-search .ss-url { color:#569cd6; }
  .ss-empty { color:#9a9a9a; }
  .ss-error { margin:4px 0; padding:4px 6px; background:#3a1a1a; border-left:3px solid #f48771; color:#f48771; white-space:pre-wrap; word-break:break-all; }
  /* 交互式 JSON 树（流查看器「交互式JSON」按钮） */
  .jt-line { line-height:1.5; }
  .jt-kids { margin-left:18px; border-left:1px dotted #333; }
  .jt-head { cursor:pointer; user-select:none; }
  .jt-head:hover { background:#2a2a2a; }
  .jt-arrow { color:#888; display:inline-block; width:14px; }
  .jt-key { color:#9cdcfe; }
  .jt-str { color:#ce9178; white-space:pre-wrap; word-break:break-all; }
  .jt-num { color:#b5cea8; }
  .jt-bool { color:#569cd6; }
  .jt-null { color:#808080; }
  .jt-count { color:#808080; }
  /* Usage docs browser: full-screen modal, generated nav, live search, copy buttons */
  #docModal { position:fixed; inset:0; background:rgba(0,0,0,.65); z-index:60; display:none; align-items:center; justify-content:center; }
  .docFrame { background:#1a1a1a; border:1px solid #555; border-radius:8px; width:min(1180px,96vw); height:92vh; display:flex; flex-direction:column; overflow:hidden; }
  .docHead { display:flex; align-items:center; gap:12px; padding:12px 16px; border-bottom:1px solid #333; flex:none; }
  .docTitle { font-size:15px; font-weight:bold; color:#d4d4d4; white-space:nowrap; }
  .docSearch { flex:1; min-width:0; background:#1e1e1e; color:#d4d4d4; border:1px solid #333; border-radius:4px; padding:6px 10px; font:inherit; }
  .docSearch:focus { outline:none; border-color:#3a6ea5; }
  .docSearchInfo { color:#9a9a9a; font-size:12px; min-width:64px; text-align:right; white-space:nowrap; }
  .docMain { display:flex; flex:1; min-height:0; }
  .docNav { width:220px; flex:none; overflow:auto; border-right:1px solid #333; padding:8px 8px 24px; }
  .docNavTitle { color:#777; font-size:11px; letter-spacing:.4px; margin:14px 8px 4px; }
  .docNavGroup:first-child .docNavTitle { margin-top:4px; }
  .docNavItem { color:#c0c0c0; font-size:13px; line-height:1.35; padding:4px 8px; border-radius:4px; border-left:2px solid transparent; cursor:pointer; }
  .docNavItem:hover { background:#252526; color:#e0e0e0; }
  .docNavItem.active { color:#4ec9b0; background:#1f2a28; border-left-color:#4ec9b0; }
  .docBody { flex:1; overflow:auto; position:relative; padding:16px 28px 60px; }
  .docSec { margin-bottom:30px; }
  .docHide { display:none !important; }
  .docBody h4 { color:#dcdcaa; margin:14px 0 6px; font-size:12.5px; }
  .docTableWrap { overflow-x:auto; margin:8px 0; }
  .docBody table { border-collapse:collapse; font-size:12px; }
  .docBody th, .docBody td { border:1px solid #333; padding:5px 9px; vertical-align:top; color:#c0c0c0; text-align:left; }
  .docBody th { background:#252526; color:#d4d4d4; white-space:nowrap; }
  .docSteps { margin:6px 0 6px 20px; color:#c0c0c0; }
  .docSteps li { margin:8px 0; }
  .docPre { position:relative; margin:8px 0; }
  .docPre pre { margin:0; background:#181818; border:1px solid #333; border-radius:6px; padding:10px 12px; color:#9ecb9e; overflow-x:auto; font:12px/1.5 Consolas,monospace; }
  .docCopyBtn { position:absolute; top:6px; right:6px; padding:2px 8px; font-size:11px; opacity:.75; }
  .docCopyBtn:hover { opacity:1; }
  .docNoResult { color:#9a9a9a; padding:24px 0; display:none; }
  .doc h3 { color:#4ec9b0; margin:14px 0 4px; font-size:13px; }
  .docSec h3 { margin-top:2px; font-size:14px; }
  .doc p { margin:4px 0; color:#c0c0c0; }
  .doc ul { margin:4px 0 4px 18px; color:#c0c0c0; }
  .doc li { margin:2px 0; }
  .doc code { background:#2a2a2a; padding:1px 5px; border-radius:3px; color:#9cdcfe; }
  .doc b { color:#d4d4d4; }
  @media (max-width:900px) { .docNav { width:180px; } .docBody { padding:14px 18px 48px; } }
  @media (max-width:640px) { .docFrame { height:96vh; } .docMain { flex-direction:column; } .docNav { width:auto; max-height:26vh; border-right:0; border-bottom:1px solid #333; } }
  /* 删除配置弹窗 */
  #cfgDelModal { position:fixed; inset:0; background:rgba(0,0,0,.55); z-index:100; display:none; align-items:center; justify-content:center; }
  #cfgDelModal .box { background:#252526; border:1px solid #444; border-radius:6px; padding:16px; min-width:320px; }
  #cfgDelModal .t { margin-bottom:10px; color:#d4d4d4; }
  #cfgDelModal select { width:100%; background:#1e1e1e; color:#d4d4d4; border:1px solid #444; border-radius:3px; padding:5px; font:inherit; }
  #cfgDelModal .err { color:#c75; margin-top:8px; min-height:16px; }
  #cfgDelModal .btns { margin-top:14px; display:flex; gap:8px; justify-content:flex-end; }
</style>
</head>
<body>
<div id="bar">
  <div class="tab active" data-tab="status">状态</div>
  <div class="tab" data-tab="logs">日志</div>
  <div class="tab" data-tab="config">配置</div>
  <span id="hint">关闭此标签页即隐藏 · 代理继续运行</span>
  <button id="docBtn" class="ghost" style="align-self:center;margin:0 12px" onclick="docOpen()">文档</button>
  <span id="verBox" style="align-self:center;margin-left:auto;padding-right:12px;color:#666;font-size:12px">__VERSION__</span>
  <span id="langBox" style="align-self:center;padding-right:12px;color:#9a9a9a">语言
    <select id="langSel" style="background:#1e1e1e;color:#d4d4d4;border:1px solid #333;border-radius:3px;padding:2px 4px;font:inherit">
      <option value="zh">中文</option>
      <option value="en">English</option>
    </select>
  </span>
</div>

<div class="pane active" id="pane-status">
  <div style="margin-bottom:8px"><span class="st idle" id="status">⚪ 连接中</span> <span id="curCfg" style="margin-left:10px;color:#888"></span>
    <button id="resetStatsBtn" class="ghost" style="margin-left:16px;padding:2px 8px">清空统计</button>
    <label style="margin-left:12px;color:#9a9a9a">保留完成流: <input id="finishedCapInput" type="number" min="0" max="200" value="15" style="width:50px;background:#1e1e1e;color:#d4d4d4;border:1px solid #333;border-radius:3px;padding:2px 4px;font:inherit"></label>
    <button id="finishedCapBtn" class="ghost" style="padding:2px 8px">设置</button>
    <span id="finishedCapMsg"></span>
    <button id="heatBtn" class="ghost" style="margin-left:12px;padding:2px 8px" onclick="document.getElementById('heatModalBody').innerHTML=heatHTML();document.getElementById('heatModal').style.display='flex'">活跃度</button>
  </div>
  <div id="cfgErrorNote" style="display:none;margin:-2px 0 8px;color:#f48771;font-size:12px">⚠ 配置未生效：<span id="cfgErrorText"></span> 代理正在用抢救出的默认配置运行，不转发任何请求 <button class="ghost" style="padding:0 6px;font-size:11px" onclick="openConfigTab()">去配置页修复</button></div>
  <div id="proxyNote" style="display:none;margin:-2px 0 8px;color:#d7ba7d;font-size:12px">⚠ 系统代理 <span id="proxyNoteAddr"></span> 未排除回环地址（NO_PROXY），Codex 会报 503；Claude Code / Grok Build 不受影响 <button class="ghost" style="padding:0 6px;font-size:11px" title="本次运行不再显示" onclick="dismissProxyNote()">×</button></div>
  <div class="cards" id="cards"></div>
  <div id="viewerBox">
    <div class="secHead" id="flightViewHead"><span id="flightViewTitle">输出查看</span> <span id="flightViewId"></span> <span id="flightViewKind">输出</span> <button id="flightViewWhatBtn" class="ghost" style="display:none">看请求体</button> <button id="flightViewSideBtn" class="ghost" style="display:none">链路:代理<->上游</button><span id="flightViewSideNote" style="color:#d7ba7d"></span> <button id="flightViewRawBtn" class="ghost" style="display:none">显示原始</button> <button id="flightViewDlBtn" class="ghost" style="display:none">下载请求体</button> <button id="flightViewDlOutBtn" class="ghost" style="display:none">下载输出</button> <button id="flightViewTreeBtn" class="ghost" style="display:none">交互式JSON</button> <button id="flightViewClose" class="ghost" style="display:none">关闭</button><span style="margin-left:14px;color:#9a9a9a;font-weight:normal"><label><input type="checkbox" id="autoTrackChk" checked>自动跟踪最新</label> <label style="margin-left:8px">预览最多 <input type="number" id="maxFlightsInput" min="1" max="20" value="3" style="width:40px;background:#1e1e1e;color:#d4d4d4;border:1px solid #333;border-radius:3px;padding:2px 4px;font:inherit"> 个</label></span></div>
    <div id="flightViewFrame"><div id="flightView"></div></div>
  </div>
  <div id="streamsBox">
    <div class="secHead">流 <span id="streamsCount" style="color:#777"></span></div>
    <div id="streamsScroll"><table id="flights"><thead><tr><th>#</th><th>model</th><th>API<span class="thq" title="协议来源：橙 [Anthropic] = Anthropic 口原生流量、紫 [translate] = Responses 口翻译成 Anthropic、琥珀 [chat] = Chat Completions 口翻译成 Anthropic。名后 [值] = 实际发给上游的思考配置最短形态，其颜色 = 词汇口径（思考是针对上游的：上游收到的都是 Anthropic 格式）——橙 = Anthropic thinking（直连原样或翻译映射后）。值：关 = thinking 关或 effort none/off；开 N = enabled+budget_tokens N；adaptive = 自适应无档；low/high/max 等档位词 = adaptive 的 effort；无 [值] = 请求体未带思考字段">?</span></th><th>token 入/出<span class="thq" title="该流的总输入 / 输出 tokens（输入 = input + 缓存读 + 缓存写），括号里是该流字节数。在途时显示头部/尾部已到达的数值，完成后才准确；未收到的一侧显示 -（如被下游取消的流 107k/-）">?</span></th><th>总时间<span class="thq" title="已完成的流：从收到下游请求到把响应全部发回下游的耗时。在途的流：从收到下游请求到现在的累计耗时">?</span></th><th>状态码</th><th>缓存命中</th><th>缓存年龄<span class="thq" title="按会话+路由并沿消息链（#N<-M 的前置关系）追踪缓存年龄：一条流开始时缓存刚被它写入，显示距现在的时长（m:ss 递增）。当下一条沿链续写的流开始时（它的前置就是这条流），这条完成行冻结为方括号（如 [4:32]），数字是旧缓存被刷新那一刻的年龄；那条在途流开始转发后（返回第一个字）也显示同一个冻结的方括号；在途流完成后旧行保留方括号并转为灰色，新行接替递增。还没有任何流接续它的完成行保持递增、不转灰。与消息链无关的旁路请求（[Title]/[Compact]/[Search]/[count_tokens] 等）和没有会话标识的请求显示 -。上游缓存真实存活期是动态的——点击「缓存命中」卡片，弹窗内有各上游（按 URL+模型归类）实测的缓存存活时间可对照">?</span></th><th>首字</th><th>tok/s</th><th>结束<span class="thq" title="已完成的流显示结束时刻。在途的流：还没有任何字节发回客户端时显示当前归属的尝试次数 [尝试N]，有一个字返回后变成 [在途]">?</span></th></tr></thead><tbody></tbody></table></div>
  </div>
</div>

<div class="pane" id="pane-logs">
  <div style="margin-bottom:6px"><span id="count">0</span> 行 · 滚轮翻历史，自动滚到底 <span style="color:#9a9a9a">（内存仅留最近 500 行，新的覆盖旧的；不会随时间堆积。落盘日志另看 log_file）</span></div>
  <pre id="log"></pre>
</div>
<button id="clearLogsBtn" class="ghost" style="position:fixed;right:16px;bottom:16px;z-index:20;display:none">清空日志</button>

<div id="cacheTip" style="display:none;position:fixed;z-index:35;background:#1a1a1a;border:1px solid #555;border-radius:6px;padding:8px 10px;max-width:540px;box-shadow:0 4px 12px rgba(0,0,0,0.5);font-size:12px"></div>
<div id="cacheModal" style="display:none;position:fixed;inset:0;background:rgba(0,0,0,0.6);z-index:40;align-items:center;justify-content:center" onclick="if(event.target===this)this.style.display='none'">
  <div style="background:#1a1a1a;border:1px solid #555;border-radius:8px;padding:20px 24px;max-width:720px;max-height:80vh;overflow:auto;position:relative">
    <button class="ghost" style="position:absolute;top:10px;right:12px" onclick="document.getElementById('cacheModal').style.display='none'">关闭</button>
    <div style="font-size:15px;margin-bottom:12px;color:#d4d4d4"><span id="cacheModalTitle">缓存命中明细（按真实上游模型）</span> <span id="cacheModalTotal" style="color:#888;font-size:12px;margin-left:8px"></span></div>
    <div id="cacheModalBody"></div>
  </div>
</div>
<div id="heatModal" style="display:none;position:fixed;inset:0;background:rgba(0,0,0,0.6);z-index:40;align-items:center;justify-content:center" onclick="if(event.target===this)this.style.display='none'">
  <div style="background:#1a1a1a;border:1px solid #555;border-radius:8px;padding:20px 24px;max-width:96vw;position:relative">
    <button class="ghost" style="position:absolute;top:10px;right:12px" onclick="document.getElementById('heatModal').style.display='none'">关闭</button>
    <div style="font-size:15px;margin-bottom:8px;color:#d4d4d4;padding-right:70px">活跃度</div>
    <div id="heatMetricRow" style="margin-bottom:12px">
      <button id="heatM0" class="ghost" style="padding:1px 8px;font-size:12px" onclick="heatSetMetric(0)">请求次数</button>
      <button id="heatM1" class="ghost" style="margin-left:4px;padding:1px 8px;font-size:12px" onclick="heatSetMetric(1)">输入+输出</button>
      <button id="heatM2" class="ghost" style="margin-left:4px;padding:1px 8px;font-size:12px;border-color:#39d353" onclick="heatSetMetric(2)">输出</button>
    </div>
    <div id="heatModalBody"></div>
  </div>
</div>
<div id="retryTip" style="display:none;position:fixed;z-index:35;background:#1a1a1a;border:1px solid #555;border-radius:6px;padding:8px 10px;max-width:540px;box-shadow:0 4px 12px rgba(0,0,0,0.5);font-size:12px"></div>
<div id="retryModal" style="display:none;position:fixed;inset:0;background:rgba(0,0,0,0.6);z-index:40;align-items:center;justify-content:center" onclick="if(event.target===this)this.style.display='none'">
  <div style="background:#1a1a1a;border:1px solid #555;border-radius:8px;padding:20px 24px;max-width:720px;max-height:80vh;overflow:auto;position:relative">
    <button class="ghost" style="position:absolute;top:10px;right:12px" onclick="document.getElementById('retryModal').style.display='none'">关闭</button>
    <div style="font-size:15px;margin-bottom:12px;color:#d4d4d4">重试明细（按路由目标模型） <span id="retryModalTotal" style="color:#888;font-size:12px;margin-left:8px"></span></div>
    <div id="retryModalBody"></div>
  </div>
</div>
<div id="clsTip" style="display:none;position:fixed;z-index:35;background:#1a1a1a;border:1px solid #555;border-radius:6px;padding:8px 10px;max-width:540px;box-shadow:0 4px 12px rgba(0,0,0,0.5);font-size:12px"></div>
<div id="clsModal" style="display:none;position:fixed;inset:0;background:rgba(0,0,0,0.6);z-index:40;align-items:center;justify-content:center" onclick="if(event.target===this)this.style.display='none'">
  <div style="background:#1a1a1a;border:1px solid #555;border-radius:8px;padding:20px 24px;max-width:720px;max-height:80vh;overflow:auto;position:relative">
    <button class="ghost" style="position:absolute;top:10px;right:12px" onclick="document.getElementById('clsModal').style.display='none'">关闭</button>
    <div style="font-size:15px;margin-bottom:12px;color:#d4d4d4">分类器明细 <span id="clsModalTotal" style="color:#888;font-size:12px;margin-left:8px"></span></div>
    <div id="clsModalBody"></div>
  </div>
</div>

<div id="docModal" onclick="if(event.target===this)docClose()">
  <div class="docFrame">
    __DOC_BODY__</div>
</div>

<div class="pane" id="pane-config">
  <div id="cfgPath"></div>
  <div style="margin-bottom:8px">
    配置文件: <select id="cfgSelect"></select>
    <button id="cfgRefreshBtn" class="ghost">刷新列表</button>
    <button id="cfgNewBtn" class="ghost">新建</button>
    <button id="cfgRenameBtn" class="ghost">重命名</button>
    <button id="cfgDelBtn" class="ghost">删除</button>
    <span id="cfgSwitchMsg"></span>
  </div>
  <textarea id="cfg" spellcheck="false"></textarea>
  <div style="margin-top:8px">
    <button id="saveBtn">保存并重载</button>
    <button id="reloadBtn" class="ghost">仅重载（不改动文件）</button>
    <button id="lazyPreviewBtn" class="ghost">预览 lazyApply 生效后 JSON</button>
    <span id="cfgMsg"></span>
  </div>
  <div id="lazyPreviewBox" style="display:none;margin-top:8px">
    <div class="dim">只读预览，不写入文件。展示每个路由类结构在补上 lazyApply 默认值后的样子；局部显式值优先，noLazyApply:true 的对象保持不变。search_fallback 只显示自身值，命中路由的 claudeSearch* 覆盖在运行时叠加。</div>
    <textarea id="lazyPreview" spellcheck="false" readonly style="width:100%;background:#1e1e1e;color:#d4d4d4;border:1px solid #333;border-radius:4px;padding:8px;font:inherit;min-height:32vh;margin-top:6px"></textarea>
    <div style="margin-top:8px">
      <button id="lazyPreviewCopyBtn" class="ghost">复制到编辑框</button>
      <button id="lazyPreviewCloseBtn" class="ghost">关闭预览</button>
      <span id="lazyPreviewMsg"></span>
    </div>
  </div>
  <div id="setupBox">
    <div style="margin-bottom:2px">
      一键配置客户端:
      <select id="setupClient">
        <option value="codex">Codex</option>
        <option value="grok">Grok Build</option>
        <option value="claude">Claude Code</option>
      </select>
      &nbsp;上下文窗口: <input id="setupCtx" type="number" value="262144" min="4096" max="2000000" style="width:84px" title="写进所选编程工具的上下文窗口（tokens）；切换工具时填入该工具的默认值，手改后保留">
      &nbsp;压缩阈值%: <input id="setupCompact" type="number" value="95" min="1" max="99" style="width:56px" title="上下文用到该百分比时自动压缩（95 = 用到 95% 触发）；切换工具时填入该工具的默认值，手改后保留">
      <span class="dim">选中哪个就显示它的命令；上下文窗口与压缩阈值对该工具生效，两行命令按上方编辑框实时生成，在对应终端粘贴回车即运行</span>
    </div>
  <div id="codexBox">
    <div class="t">Codex 一键配置 —— 地址取自 responses_listen，模型名使用 Codex 内置（不写死）</div>
    <div id="codexEnable" style="display:none">
      当前配置没有 responses_listen，Responses API 监听口未启用。要为本配置增加 Responses API 功能吗？
      <button id="codexEnableBtn">是，添加并保存</button>
      <span id="codexEnableMsg"></span>
      <div class="dim">会在上方 JSON 的 "listen" 行后加一行 "responses_listen": "127.0.0.1:8081"（端口可改）并立即保存；监听口随保存即时启动，不用重启代理。</div>
    </div>
    <div id="codexGen">
    <div style="margin-bottom:6px">
      操作: <select id="codexAction">
        <option value="">写入代理配置（使用编程工具内置的模型名）</option>
        <option value="__restore__">还原配置</option>
      </select>
      <span id="codexMsg"></span>
    </div>
    <div class="cmdRow"><span class="os">Windows（PowerShell）</span><code id="codexCmdWin"></code><button id="codexCopyWin" class="ghost">复制</button></div>
    <div class="cmdRow"><span class="os">macOS / Linux（终端）</span><code id="codexCmdSh"></code><button id="codexCopySh" class="ghost">复制</button></div>
    <details class="setupHelp"><summary>说明与细节</summary>
    <div class="dim">命令从本代理拉取按当前配置烤好的脚本并直接执行（免交互、免官方登录、token 占位——真实 key 由上面路由的 api 注入）；脚本先备份再改写 ~/.codex/config.toml，命令只有两个动作：写入代理配置与还原配置。「写入代理配置」把 config.toml 当作全新安装重建：只保留权限类顶层键（approval_policy、approvals_reviewer、sandbox_mode、permission_profile）与权限/信任段（[projects.*]、[windows]、[sandbox_workspace_write]、[permissions.*]、[permission_profiles.*]），写入本代理的 provider 接法（含 forced_login_method = "api"）、共享的窗口设置（顶层 model_context_window = 上下文窗口，model_auto_compact_token_limit = floor(上下文窗口 × 压缩阈值 / 100)）以及联网开关（顶层 web_search = "live"，provider 段 supports_standalone_web_search = true）；model、model_catalog_json、其它 model_providers、[tui]/[mcp_servers] 等客户端状态段一律丢弃——配置里不会留下旧模型名或旧 provider。脚本绝不写任何模型名，也不写 model_catalog_json：Codex 始终使用它自己版本内置的模型名与内置默认模型；联网由上述开关打开，Codex 的原生联网搜索会把自己的 web.run 工具交给模型，并把搜索请求发到本代理的 POST /v1/alpha/search。旧版本脚本写过的 proxy429-models.json 由脚本清理；用户自己的模型目录文件（含该路径上原有的文件）原样保留，重跑与还原都不碰，重跑改写前的 config.toml 另存为 backup-proxy429/config.toml.prev。聊天记录在 sessions/ 与 sqlite 状态文件里不受影响。选「还原配置」得到的是首次安装前的完整还原（安装后的手动改动会一并丢弃）。上下文窗口与压缩阈值取上方的共享设置；改了 responses_listen 点「保存并重载」后监听口即按新地址生效，命令跟着变。</div>
    </details>
    </div>
  </div>
  <div id="grokBox" style="display:none">
    <div class="t">Grok 一键配置 —— 地址取自 responses_listen；只写地址、开关与窗口设置，模型名保持 Grok 原生</div>
    <div id="grokEnable" style="display:none">
      当前配置没有 responses_listen，Responses API 监听口未启用。要为本配置增加 Responses API 功能吗？
      <button id="grokEnableBtn">是，添加并保存</button>
      <span id="grokEnableMsg"></span>
      <div class="dim">会在上方 JSON 的 "listen" 行后加一行 "responses_listen": "127.0.0.1:8081"（端口可改）并立即保存；监听口随保存即时启动，不用重启代理。</div>
    </div>
    <div id="grokGen">
    <div style="margin-bottom:6px">
      操作: <select id="grokAction">
        <option value="">写入代理配置（使用编程工具内置的模型名）</option>
        <option value="__restore__">还原配置</option>
      </select>
      &nbsp;<label title="勾选后脚本还会把 [compaction.pruning] 的 retained 设为 &quot;after_request&quot;（低于半个上下文窗口的请求不再重写已存历史）：缓存的前缀得以保留。取消勾选则反过来：删掉脚本写过的 retained（表里只剩它时整张表一并去掉，别的键不动）。命令总是显式带 cache=1 或 cache=0，所以这个勾选随时可以来回切，重跑一次命令、新开 Grok 会话即生效。写入代理配置本身还会把 [features] remote_fetch 置为 false（启动不拉模型列表，保留 Grok 内置目录）"><input type="checkbox" id="grokCache"> 缓存友好</label>
      <span id="grokMsg"></span>
    </div>
    <div class="cmdRow"><span class="os">Windows（PowerShell）</span><code id="grokCmdWin"></code><button id="grokCopyWin" class="ghost">复制</button></div>
    <div class="cmdRow"><span class="os">macOS / Linux（终端）</span><code id="grokCmdSh"></code><button id="grokCopySh" class="ghost">复制</button></div>
    <details class="setupHelp"><summary>说明与细节</summary>
    <div class="dim">命令从本代理拉取按当前配置烤好的脚本并直接执行（安装免交互、token 占位——真实 key 由上面路由的 api 注入）；脚本先备份再改写 ~/.grok/config.toml（目录随 GROK_HOME），命令只有两个动作：写入代理配置与还原配置；选「还原配置」得到的命令会先确认、再把首次安装前的备份还原回去（整份文件回到安装前状态，安装后的手动改动会一并丢弃）。脚本不写默认模型：[endpoints] 表的 xai_api_base_url 指向本代理——聊天与 Grok 内置联网搜索的子请求都发往这里（本代理把搜索翻译成上游原生搜索），所有模型配置（含内置模型与未来版本新增、脚本没见过的 id）都跟随它，客户端升级后原生 grok 模型仍走本代理、无需重跑。脚本绝不写 models_base_url：实测（Grok Build 1.0.100）只要该键存在，Grok 就跳过内置模型目录，/model 菜单一个模型都不列，任何 [endpoints] 下的 models_base_url（含旧版本脚本写过的）都会被删除。[features] 表的 remote_fetch 置为 false：启动不再拉取模型列表，Grok 保留自己版本的内置模型目录，/model 菜单显示原生 grok 名（随客户端升级自动更新），本代理用 routes 的 pattern 匹配这些原生名完成路由。窗口设置：脚本把 [session] 的 auto_compact_threshold_percent 写成压缩阈值，并对 grok models 列出的每个内置模型写 [model."<id>"] context_window = 上下文窗口（已有的同名表只改/补 context_window，其它键保留；缺的表按列出顺序追加）；列不出模型（grok 未安装或执行失败）时只写会话级阈值并明确警告，Grok 升级后新增的模型不在这次的列表里，重跑一次即可补上。旧版本脚本写过的 [model.*] 条目与 [models] default/web_search 会在首次用本版本时清理：备份里原有的同名设置会被恢复，default_reasoning_effort 等其它键不动。XAI_API_KEY 只是占位（Grok 会把它带在请求上，代理不校验）：Windows 脚本在未设置时把占位值 proxy429 持久化到用户环境变量，macOS/Linux 脚本在未设置时把带标记的 export 块写进当前 shell 的启动脚本（~/.zshrc、~/.bashrc 或 ~/.profile；新终端生效，当前终端要 source 或重开），两边的还原配置都会撤掉它——没有这个变量 Grok 首次启动会弹 grok.com 登录窗。勾选「缓存友好」后脚本还会把 [compaction.pruning] 的 retained 设为 "after_request"（已有该表则只改这一个键，没有则追加该表）：低于半个上下文窗口的请求不再重写已存历史，缓存的前缀得以保留。取消勾选则删掉脚本写过的这个 retained（表里只剩它时整张表去掉，其它键保留），所以这个勾选可以随时来回切，重跑一次命令、新开一个 Grok 会话即生效。会话早期标题刷新的缓存问题由代理端修复（配置项 fixGrokTitleToolsMiss），无需脚本配置。改了 responses_listen 点「保存并重载」后监听口即按新地址生效，命令跟着变。</div>
    </details>
    </div>
  </div>
  <div id="claudeBox" style="display:none">
    <div class="t">Claude Code 一键配置 —— 地址取自 listen（Anthropic 口），模型名使用 Claude Code 内置（不写死）</div>
    <div id="claudeGen">
    <div style="margin-bottom:6px">
      操作: <select id="claudeAction">
        <option value="">写入代理配置（使用编程工具内置的模型名）</option>
        <option value="__restore__">还原配置</option>
      </select>
      <span id="claudeMsg"></span>
    </div>
    <div class="cmdRow"><span class="os">Windows（PowerShell）</span><code id="claudeCmdWin"></code><button id="claudeCopyWin" class="ghost">复制</button></div>
    <div class="cmdRow"><span class="os">macOS / Linux（终端）</span><code id="claudeCmdSh"></code><button id="claudeCopySh" class="ghost">复制</button></div>
    <details class="setupHelp"><summary>说明与细节</summary>
    <div class="dim">命令从本代理拉取按当前配置烤好的脚本并直接执行（安装免交互；Claude Code 用 ANTHROPIC_AUTH_TOKEN，代理不校验它，真实 key 由上面路由的 api 注入）。脚本写环境变量而不是配置文件：Windows 写用户级变量（新开任意终端生效，含 cmd/PowerShell/Git Bash）；macOS/Linux 往当前 shell 的启动脚本（~/.zshrc、~/.bashrc 或 ~/.profile）追加一段带标记的 export 块（新开终端或 source 后生效）。命令只有两个动作：写入代理配置与还原配置。「写入代理配置」写 ANTHROPIC_BASE_URL（上面 listen 的地址）、ANTHROPIC_AUTH_TOKEN=proxy429 占位，以及 CLAUDE_CODE_AUTO_COMPACT_WINDOW = floor(上下文窗口 × 压缩阈值 / 100)（上方的共享设置）。脚本绝不写 ANTHROPIC_MODEL：Claude Code 使用自己内置的模型名；若该变量已设置，脚本只打印一行警告、原样保留（旧版本脚本写过的值会随它的块被移除）。「还原配置」得到的命令会先确认再撤销：Windows 恢复首次安装前记录的用户级取值（base URL、token、窗口三个变量，安装后手改过的值不动），macOS/Linux 只删除这段带标记的块、启动脚本其他行原样保留。若设置了 ANTHROPIC_API_KEY，Claude Code 可能改用 x-api-key 认证，只认 Authorization: Bearer 的上游（如火山方舟）会返回 401——脚本会提示但不会替你改动。改了 listen 点「保存并重载」后地址即生效，命令跟着变。</div>
    </details>
    </div>
  </div>
  </div>
</div>

<div id="cfgDelModal">
  <div class="box">
    <div class="t">选择要删除的配置（当前生效的配置不可删除）：</div>
    <select id="cfgDelSelect"></select>
    <div class="err" id="cfgDelMsg"></div>
    <div class="btns">
      <button id="cfgDelCancelBtn" class="ghost">取消</button>
      <button id="cfgDelConfirmBtn" class="danger">确认删除</button>
    </div>
  </div>
</div>

<script>
const logEl = document.getElementById('log');
const stEl  = document.getElementById('status');
// The status lamp's label changes length (空闲 / 流式中 / 等待首字节), and an inline span would shove the
// config name, inputs and buttons after it left and right on every poll. Measure the known labels once and
// lock the span to the widest one, so the row stays put; the disconnected state drops the lock below so its
// longer warning still shows in full.
const statusSlot = (() => {
  const probe = document.createElement('span');
  probe.className = 'st';
  probe.style.cssText = 'position:absolute;left:-9999px;top:0;visibility:hidden;white-space:nowrap';
  document.body.appendChild(probe);
  let w = 0;
  for (const t of ['⚪ 连接中','🟢 流式中','🟡 等待首字节','⚪ 空闲']) {
    probe.textContent = t;
    w = Math.max(w, probe.offsetWidth);
  }
  probe.remove();
  return (w + 2) + 'px';
})();
stEl.style.width = statusSlot;
// 状态页两段常驻布局的高度规划：
//   输出查看 = clamp(110, 26% 面板高, 320)，永远占位（未选中时显示占位提示），固定在表格上方
//   流表格   = 剩余全部高度（flex:1），表头 sticky、内部滚动
// 面板高度锁成「视口 − 页签栏」并且不再设 min-height：页面自己不出滚动条（那会变成第二根），
// 窗口矮就压缩各区域；因此两块的 y 坐标在任何流量状态下都恒定。
function fitStatusLayout(){
  const bar = document.getElementById('bar');
  const pane = document.getElementById('pane-status');
  if(!bar || !pane) return;
  const paneH = Math.max(0, window.innerHeight - bar.getBoundingClientRect().height);
  pane.style.height = paneH + 'px';
  pane.style.setProperty('--viewerH', Math.round(Math.min(320, Math.max(110, paneH*0.26))) + 'px');
}
const cardsEl = document.getElementById('cards');
const flightsBody = document.querySelector('#flights tbody');
let stick = true;
let cfgLoaded = false;
let cfgPollTimer = null; // 配置页激活时定时轮询配置文件列表，切走清掉
let lastCfgFiles = null; // 上次配置列表签名，未变化跳过重绘避免下拉闪烁
let selectedFlight = 0; // 当前查看的在途流 id（0=未查看）
let autoTrack = true; // 勾选时 poll 自动跟踪最新在途流（id 最大=最新），不勾选则用户手选
let maxFlights = 3; // 自动跟踪多流模式下最多并排显示多少个在途流（最新 N 个），防止太多太细
let flightViewRaw = false; // 查看区显示模式：false=解析文本，true=原始 SSE
let flightEnded = false; // 选中的流是否已结束（结束后停止拉取，保留最后内容）
let flightViewWhat = 'resp'; // 手选单流查看内容四态：'req'=请求体，'resp'=输出[渲染]（SSE 解析成可读文本，默认），'raw'=输出[流式原始]（SSE 原文），'asm'=输出[非流式]（事件流组装成最终 JSON）（仅手选单流可切，「看…」按钮按 请求体→输出[渲染]→输出[流式原始]→输出[非流式] 循环）
let lastReqRaw = ''; // 当前选中流当前链路侧的请求体缓存（切到 req 或切链路侧时拉一次；请求体静态不变）
let flightViewSide = 'up'; // 查看链路侧：'up'=代理↔上游（默认观测面），'down'=下游↔代理；请求体/输出共用，点「链路」按钮切换
let fullStoreOn = false; // 储存完整结构体恒为开启（以服务端下发为准）：true=可下载完整请求体/输出
let flightFlags = {}; // 流 id -> {rt: 请求体被截断, hf: 仍持有完整输出}，poll 时在途/完成两表下发，用于置灰下载按钮
let flightViewTree = false; // 单流交互式 JSON 树视图：true=查看区显示可折叠树（点击时的静态快照，poll 不刷新）
let flightViewTreeManual = false; // 用户本次选择内手动点过「交互式JSON/退出交互」：钉住其选择，自动成树不再介入（重选流时复位）
let lastRaw = ''; // 单流模式：最后一次拉到的 raw SSE（模式切换重渲染 + 流结束后保留）
let autoRaws = {}; // 自动跟踪多流模式：每个在途流 id -> 最近 raw（模式切换重渲染用）

// 两段常驻布局：首次按当前值定尺寸，之后窗口变化都重算一次。
fitStatusLayout();
window.addEventListener('resize', fitStatusLayout);

// 标签切换
document.querySelectorAll('.tab').forEach(t => {
  t.onclick = () => {
    document.querySelectorAll('.tab').forEach(x => x.classList.remove('active'));
    document.querySelectorAll('.pane').forEach(x => x.classList.remove('active'));
    t.classList.add('active');
    document.getElementById('pane-' + t.dataset.tab).classList.add('active');
    if (t.dataset.tab === 'status') fitStatusLayout(); // 页签栏高度可能刚变（语言/换行），状态页高度按最新测量
    document.getElementById('clearLogsBtn').style.display = (t.dataset.tab === 'logs') ? 'block' : 'none';
    if (t.dataset.tab === 'logs') stick = true, window.scrollTo(0, document.body.scrollHeight);
    if (cfgPollTimer){ clearInterval(cfgPollTimer); cfgPollTimer=null; }
    if (t.dataset.tab === 'config'){
      if(!cfgLoaded) loadConfig(); else loadConfigList();
      cfgPollTimer = setInterval(loadConfigList, 3000);
      genCodexCmds();
      genGrokCmds();
      genClaudeCmds();
    }
  };
});

window.addEventListener('scroll', () => {
  stick = (window.innerHeight + window.scrollY) >= (document.body.scrollHeight - 30);
});

// ---- Usage docs browser ----
// The doc body arrives whole via the page's doc placeholder (logViewerDocZH / logViewerDocEN in doc.go). The nav is
// generated from the section elements, so the two languages never drift. Any UI text in this block comes
// from the body's data attributes, keeping the shared script language-neutral.
let docQuery = '';
// docGo sets this while a programmatic scroll settles; the spy must not override the clicked item (at the bottom of
// the body the "clamped to the last section" rule would otherwise steal the highlight from the section just picked).
let docNavLock = 0;
function docOpen(){
  document.getElementById('docModal').style.display = 'flex';
  docInit();
  const s = document.getElementById('docSearch');
  if(s && !docQuery) s.focus();
  docSpy();
}
function docClose(){
  document.getElementById('docModal').style.display = 'none';
}
function docInit(){
  const nav = document.getElementById('docNav');
  if(nav.dataset.built) return;
  nav.dataset.built = '1';
  const body = document.getElementById('docBody');
  let groupName = null, groupBox = null;
  body.querySelectorAll('.docSec').forEach(sec => {
    sec.dataset.search = sec.textContent.toLowerCase(); // cached before the copy buttons join the text
    const name = sec.dataset.group || '';
    if(name !== groupName){
      groupName = name;
      groupBox = document.createElement('div');
      groupBox.className = 'docNavGroup';
      const title = document.createElement('div');
      title.className = 'docNavTitle';
      title.textContent = name;
      groupBox.appendChild(title);
      nav.appendChild(groupBox);
    }
    const item = document.createElement('div');
    item.className = 'docNavItem';
    item.dataset.target = sec.id;
    item.textContent = sec.querySelector('h3').textContent;
    item.title = item.textContent;
    item.onclick = () => docGo(sec.id);
    groupBox.appendChild(item);
  });
  body.querySelectorAll('pre[data-copy]').forEach(pre => {
    const wrap = document.createElement('div');
    wrap.className = 'docPre';
    pre.parentNode.insertBefore(wrap, pre);
    wrap.appendChild(pre);
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'ghost docCopyBtn';
    btn.dataset.copy = pre.dataset.copy;
    btn.dataset.done = pre.dataset.done;
    btn.textContent = pre.dataset.copy;
    btn.onclick = () => docCopy(pre, btn);
    wrap.appendChild(btn);
  });
  body.addEventListener('scroll', docSpy, {passive:true});
  document.addEventListener('keydown', docKey);
}
function docGo(id, silent){
  const sec = document.getElementById(id);
  const body = document.getElementById('docBody');
  if(!sec || !body) return;
  docNavLock = Date.now() + 900;
  body.scrollTo({top: Math.max(0, sec.offsetTop - 8), behavior: silent ? 'auto' : 'smooth'});
  docSetActive(id);
}
function docSetActive(id){
  document.querySelectorAll('#docNav .docNavItem').forEach(it => {
    it.classList.toggle('active', it.dataset.target === id);
  });
}
function docSpy(){
  if(docQuery || Date.now() < docNavLock) return;
  const body = document.getElementById('docBody');
  if(!body) return;
  const secs = body.querySelectorAll('.docSec');
  let cur = '';
  const top = body.scrollTop + 60;
  secs.forEach(sec => { if(sec.offsetTop <= top) cur = sec.id; });
  if(body.scrollTop + body.clientHeight >= body.scrollHeight - 4 && secs.length) cur = secs[secs.length-1].id;
  if(cur) docSetActive(cur);
}
function docFilter(q){
  docQuery = String(q || '').trim().toLowerCase();
  const body = document.getElementById('docBody');
  const info = document.getElementById('docSearchInfo');
  const none = document.getElementById('docNoResult');
  if(!body) return;
  let count = 0;
  body.querySelectorAll('.docSec').forEach(sec => {
    const hit = !docQuery || sec.dataset.search.includes(docQuery);
    sec.classList.toggle('docHide', !hit);
    if(hit) count++;
  });
  document.querySelectorAll('#docNav .docNavItem').forEach(it => {
    const sec = document.getElementById(it.dataset.target);
    it.classList.toggle('docHide', !!sec && sec.classList.contains('docHide'));
  });
  document.querySelectorAll('#docNav .docNavGroup').forEach(g => {
    const any = Array.from(g.querySelectorAll('.docNavItem')).some(it => !it.classList.contains('docHide'));
    g.classList.toggle('docHide', !any);
  });
  if(info) info.textContent = docQuery ? count + ' ' + info.dataset.label : '';
  if(none) none.style.display = (docQuery && !count) ? 'block' : 'none';
  if(docQuery) body.scrollTo({top: 0, behavior: 'auto'});
  else docSpy();
}
function docSearchKey(ev){
  if(ev.key === 'Escape'){
    ev.stopPropagation();
    if(ev.target.value){ ev.target.value = ''; docFilter(''); }
    else docClose();
  } else if(ev.key === 'Enter'){
    const first = document.querySelector('#docBody .docSec:not(.docHide)');
    if(first) docGo(first.id);
  }
}
function docKey(ev){
  if(ev.key !== 'Escape') return;
  const m = document.getElementById('docModal');
  if(m && m.style.display === 'flex') docClose();
}
function docCopy(pre, btn){
  const flash = txt => {
    btn.textContent = txt;
    setTimeout(() => { btn.textContent = btn.dataset.copy; }, 1200);
  };
  const done = () => flash(btn.dataset.done);
  const failed = () => flash('✗');
  const fallback = () => {
    const ta = document.createElement('textarea');
    ta.value = pre.textContent;
    ta.style.position = 'fixed';
    ta.style.opacity = '0';
    document.body.appendChild(ta);
    ta.select();
    let ok = false;
    try { ok = document.execCommand('copy'); } catch (e) { ok = false; } finally { ta.remove(); }
    if(ok) done(); else failed();
  };
  if(navigator.clipboard && navigator.clipboard.writeText){
    navigator.clipboard.writeText(pre.textContent).then(done, fallback);
  } else fallback();
}
function docOpenConfig(){
  docClose();
  const tab = document.querySelector('.tab[data-tab="config"]');
  if(tab) tab.click();
}
function lastTag(f){ return (f && f.last) ? '<span title="Last #'+f.last+'">&lt;-'+f.last+'</span>' : ''; }
function fmtBytes(n){
  if(n<1024) return n+'B';
  if(n<1048576) return (n/1024).toFixed(1)+'KB';
  return (n/1048576).toFixed(2)+'MB';
}
// token 入/出 单元格：token 数值后紧跟括号内的字节数（如 22k/- (1.2MB)），
// 合并表格后不再单设字节列；在途时字节就是当前已传量，会随轮询增长。
function tokensCell(t, bytes){
  var tok = (!t || t==='-') ? '-' : esc(t);
  var size = (bytes===undefined || bytes===null) ? '' : ' <span style="color:#777">('+fmtBytes(bytes)+')</span>';
  return '<td>'+tok+size+'</td>';
}
// model 列单元格：有 searchPrompt 时整个 td 加 title，hover 显示系统原生提示词（宽度自适应、无滚动条）。
// routeReason 非 0（透传）时前置 [标签]，一眼看出是什么原因路由的（如 [Fast]claude-sonnet-5 -> glm-5.2）。
// countTokens 为 true（/v1/messages/count_tokens 探针）时前置灰色 [count_tokens]：
// 这类流原始内容只有 {"input_tokens":N}，没标记看着像空响应。
// API 来源（[Anthropic]/[Response]/[translate]）在独立 API 列显示，见 apiCell，不在本列。
function modelCell(f){
  var model = f.model;
  var tag = routeTag(f.routeReason);
  if(tag) model = tag + model;
  // [Compact] marks a client context-compaction request; finished rows fold the reduction percent in
  // ([Compact 88%], the full numbers on hover). The compactEffort level rides the model string's [level] slot.
  if(f.compaction) model = '<span style="color:#ce9178"'+(f.compactSave?' title="'+escAttr(f.compactSave)+'"':'')+'>[Compact'+(f.compactSavePct?' '+esc(f.compactSavePct):'')+']</span>' + model;
  // [Title] marks one of Grok Build's title side calls: 1.x's whole-conversation replay (without the tools
  // list) or 2.0's first-prompt / whole-conversation calls. Only the 1.x replay takes the tools restore
  // behind fixGrokTitleToolsMiss; the badge itself only reports the detection, in flight and finished alike.
  if(f.titleRefresh) model = '<span style="color:#c586c0">[Title]</span>' + model;
  // 独立搜索子代理徽标：所有标记命中挂 [Search]，摘要注入成功升级为 [SearchSummary-档位]（青绿 #4ec9b0，与路由标签淡蓝区分）
  if(f.searchMarker) model = (f.searchLevel ? '<span style="color:#4ec9b0">[SearchSummary-'+esc(f.searchLevel)+']</span>' : '<span style="color:#4ec9b0">[Search]</span>') + model;
  if(f.countTokens) model = '<span style="color:#9d9d9d">[count_tokens]</span>' + model;
  // 工具调用标签（"[Read*1][Edit*3]"）：跟在 model 链后，金色区分；来自服务端 toolCallsTag 的已格式化串，转义后插入
  // （注意：本函数内局部变量不能叫 esc——var 声明提升会遮蔽全局 esc()，上面这行就会拿不到函数）
  if(f.tools) model = model + '<span style="color:#d7ba7d">' + esc(f.tools) + '</span>';
  // 剥块红标 [剥N]：该流剥掉的回放搜索块总数（对话水位+400 兜底）；只在在途流挂本列，
  // 完成流改挂缓存命中列（见行模板）——同一红标两处只出现一处，避免重复计数观感
  if(f.stripped > 0) model = model + '<span style="color:#f48771">[剥' + f.stripped + ']</span>';
  if(!f.searchPrompt) return '<td>'+model+'</td>';
  return '<td title="'+escAttr(f.searchPrompt)+'">'+model+'</td>';
}
// API 列单元格：协议来源 + 思考值合一格（省一列）——
// 名部分：空 = Anthropic 口原生流量（Claude Code 等，橙色 [Anthropic]，#d97757 = Claude 珊瑚橙）；
// 'responses-raw' = Responses 口原生透传（路由配了 url_response_api，绿色 [Response]，#2bbf8a = ChatGPT 绿 #10a37f 的提亮版）；
// 'responses' = Responses 口翻译成 Anthropic 走主管线（紫色 [translate]，沿用旧 model 列前缀的颜色）;
// 'chat' = Chat Completions 口翻译成 Anthropic 走主管线（琥珀 [chat]，Grok Build 内置模型流量）。
// 思考值（实际发给上游的思考配置最短形态：关 / 开 N / adaptive / high·max 等档位词）紧跟名后 [值]，
// 颜色 = 词汇口径。思考是针对上游的——非透传流上游收到的都是 Anthropic 格式（直连原样、翻译映射后），
// 故只有两色：橙 #d97757=Anthropic thinking 口径、绿 #2bbf8a=Responses reasoning 口径（仅透传）。
// 所以紫色 [translate] 名后跟的是橙值。关也带色：绿关 vs 橙关能看出是哪侧关的。无思考字段时裸名无 [值]。
function apiCell(translated, think, thinkFrom, thinkTo){
  var name, color;
  if(translated === 'responses-raw'){ name = '[Response]'; color = '#2bbf8a'; }
  else if(translated === 'chat'){ name = '[chat]'; color = '#d7ba7d'; }
  else if(translated){ name = '[translate]'; color = '#c586c0'; }
  else { name = '[Anthropic]'; color = '#d97757'; }
  var html = '<span style="color:'+color+'">'+name+'</span>';
  if(thinkTo){
    // Body-side thinking rewrite badge [from->to] (route effort pin / compactEffort pin on a compaction request / search sub-agent rewrite; empty from = the request had no thinking field, shown as auto), teal; replaces the normal [think] badge when present
    html += '<span style="color:#4ec9b0">['+esc((thinkFrom||'auto')+'->'+thinkTo)+']</span>';
  } else if(think === 'off->low'){
    // convertOff2Low 升级流双色徽标：off 用翻译紫（下游口径：它发的是关思考），
    // low 用 Anthropic 橙（上游口径：实际发给上游的 low 思考）。
    html += '<span style="color:#c586c0">[off</span><span style="color:#9a9a9a">-&gt;</span><span style="color:#d97757">low]</span>';
  } else if(think){
    var tc = translated==='responses-raw' ? '#2bbf8a' : '#d97757';
    html += '<span style="color:'+tc+'">['+esc(think)+']</span>';
  }
  return '<td>'+html+'</td>';
}
// 路由原因 -> model 列前缀标签（与 main.go route* 枚举对齐：0透传 1pattern 2分类器 3fast 4多模态 5搜索）。
// 透传不加前缀；标签淡蓝色与 model 链区分。
function routeTag(r){
  var tags = ['','[Pattern]','[分类器]','[Fast]','[多模态]','[搜索]'];
  if(!tags[r]) return '';
  return '<span style="color:#7ec8e3">'+tags[r]+'</span>';
}
// 在途流状态灯：转发中(绿)/等待首字节(黄)/请求阶段(白)，用 emoji 与顶部连接状态灯同等大小。
function flightDot(f){
  if(f.stage===3) return '🟢';
  if(f.stage>=1) return '🟡';
  return '⚪';
}
// 转义 & < >，innerHTML 安全插入用户内容（tool input/搜索结果可能含 <>）。
function esc(s){
  return String(s).replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;');
}
// 转义 & < > "，供双引号属性（title="…"）安全插入；文本节点仍用 esc。
function escAttr(s){
  return esc(s).replace(/"/g,'&quot;');
}
// 解析 SSE 原文为 HTML：按到达顺序提取 text/thinking/tool_use/server_tool_use/web_search_tool_result，
// 每类独立成块渲染（tool 各起新行），"啥都渲染"。后端只 tee raw，解析放前端避免影响透传热路径。
function parseSSEHTML(raw){
  var blocks = [];          // 按顺序: {type:'text'|'think'|'tool'|'search', ...}
  var idx = {};             // content_block index -> block（input_json_delta 回填用）
  var rIdx = {};            // Responses 透传流：output_item id -> block（arguments delta / done 回填用）
  var curText = null, curThink = null;
  function textBlock(){ if(!curText){ curText = {type:'text', text:''}; blocks.push(curText); } return curText; }
  function thinkBlock(){ if(!curThink){ curThink = {type:'think', text:''}; blocks.push(curThink); } return curThink; }
  // web_search_tool_result 的 content 正常是 web_search_result 数组；上游出错时给的是
  // {type:'web_search_tool_result_error', error_code} 对象，照错误块渲染，不能把它当数组用。
  function searchBlock(content){
    if(Array.isArray(content)) return {type:'search', results: content};
    var ec = (content && (content.error_code || content.type)) || '';
    return {type:'error', msg: 'web_search_tool_result ' + ec};
  }
  // Responses output 数组 → blocks（response.completed 兜底与非流式 response 对象共用）：
  // message→text、reasoning→think、function_call/custom_tool_call→tool、web_search_call→search。
  function renderResponsesOutput(output){
    output.forEach(function(it){
      if(!it || !it.type) return;
      if(it.type === 'message' && Array.isArray(it.content)){
        it.content.forEach(function(c){
          if(c && c.type === 'output_text' && c.text) blocks.push({type:'text', text:c.text});
        });
      } else if(it.type === 'reasoning' && Array.isArray(it.summary)){
        var t = it.summary.map(function(s){ return (s && s.text) || ''; }).join('');
        if(t) blocks.push({type:'think', text:t});
      } else if(it.type === 'function_call' || it.type === 'custom_tool_call'){
        blocks.push({type:'tool', name: it.name || it.type, input: it.arguments || it.input || ''});
      } else if(it.type === 'web_search_call'){
        var act = it.action || {};
        var srcs = Array.isArray(act.sources) ? act.sources.map(function(s){ return {title:'', url: (s && s.url) || s || ''}; }) : [];
        blocks.push({type:'search', query: act.query || '', results: srcs});
      }
    });
  }
  raw.split('\n').forEach(function(line){
    if(line.indexOf('data:') !== 0) return;
    var p = line.slice(5).trim();
    if(p === '' || p === '[DONE]') return;
    var j;
    try { j = JSON.parse(p); } catch(e) { return; }
    // error 事件：流内错误（限流/overloaded 等），显示错误信息。
    // 兼认 Responses 的扁平 error 事件（{type:'error', code, message}，无嵌套 error 对象）。
    if(j.type === 'error' && (j.error || j.message)){
      blocks.push({type:'error', msg: (j.error && (j.error.message || j.error.type)) || j.message || 'error'});
      curText = null; curThink = null;
      return;
    }
    // ---- Responses 原生透传流（url_response_api）：事件名 response.*，须在通用 delta 兜底前分流 ----
    if(j.type === 'response.output_text.delta' && j.delta != null){ textBlock().text += j.delta; return; }
    if(j.type === 'response.reasoning_summary_text.delta' && j.delta != null){ thinkBlock().text += j.delta; return; }
    if(j.type === 'response.function_call_arguments.delta' && j.delta != null){
      // 按 item_id 回填；added 丢失/在途截断时退回最近 tool 块，再没有就新建
      var fb = rIdx[j.item_id];
      if(!fb){ for(var k = blocks.length-1; k >= 0; k--){ if(blocks[k].type === 'tool'){ fb = blocks[k]; break; } } }
      if(!fb){ fb = {type:'tool', name:'function_call', input:''}; blocks.push(fb); curText = null; curThink = null; }
      fb.input += j.delta;
      return;
    }
    if(j.type === 'response.output_item.added' || j.type === 'response.output_item.done'){
      var it = j.item;
      if(!it || !it.type) return;
      if(it.type === 'function_call' || it.type === 'custom_tool_call'){
        var rtb = rIdx[it.id];
        if(!rtb){ rtb = {type:'tool', name: it.name || it.type, input:''}; blocks.push(rtb); if(it.id) rIdx[it.id] = rtb; curText = null; curThink = null; }
        if(it.name) rtb.name = it.name; // done 事件里的 name 可能更全
        // done 时 arguments 兜底回填：delta 被截断/丢失时好歹显示完整入参；delta 已填过就不覆盖
        if(j.type === 'response.output_item.done' && !rtb.input && it.arguments) rtb.input = it.arguments;
      } else if(it.type === 'web_search_call'){
        var rsb = rIdx[it.id];
        if(!rsb){ rsb = {type:'search', query:'', results:[]}; blocks.push(rsb); if(it.id) rIdx[it.id] = rsb; curText = null; curThink = null; }
        var act = it.action || {};
        if(act.query && !rsb.query) rsb.query = act.query;
        if(Array.isArray(act.sources) && rsb.results.length === 0){
          rsb.results = act.sources.map(function(s){ return {title:'', url: (s && s.url) || s || ''}; });
        }
      } else if(it.type === 'reasoning' && Array.isArray(it.summary)){
        // 只在 added 时 summary 已带文本才兜底渲染（部分端点一次性给全）；
        // 流式场景 summary 起始为空、由 reasoning_summary_text.delta 填充，这里不重复渲染
        var rt = it.summary.map(function(s){ return (s && s.text) || ''; }).join('');
        if(rt && j.type === 'response.output_item.added') blocks.push({type:'think', text:rt});
      }
      return;
    }
    if(j.type === 'response.completed' && j.response){
      // 长流归档只留尾部（flightContentCap）：delta 全被截掉时，终局事件里的完整 output 是最后兜底
      if(blocks.length === 0 && Array.isArray(j.response.output)) renderResponsesOutput(j.response.output);
      return;
    }
    if(j.type === 'response.failed'){
      var fe = j.response && j.response.error;
      blocks.push({type:'error', msg: (fe && (fe.message || fe.code)) || 'response.failed'});
      curText = null; curThink = null;
      return;
    }
    if(j.type === 'response.incomplete') return; // 终局标记，内容已随 delta 渲染
    // content_block_start：tool_use / server_tool_use / web_search_tool_result 建块
    if(j.type === 'content_block_start' && j.content_block){
      var cb = j.content_block;
      if(cb.type === 'tool_use' || cb.type === 'server_tool_use'){
        var tb = {type:'tool', name: cb.name || cb.type, input: ''};
        blocks.push(tb); idx[j.index] = tb; curText = null; curThink = null;
      } else if(cb.type === 'web_search_tool_result'){
        var sb = searchBlock(cb.content);
        blocks.push(sb); idx[j.index] = sb; curText = null; curThink = null;
      } else if(cb.type === 'redacted_thinking'){
        blocks.push({type:'think', text: '[已编辑思考（加密）]'});
        curText = null; curThink = null;
      }
      return;
    }
    // content_block_delta：text/thinking 累加，input_json_delta 回填到对应 tool
    if(j.type === 'content_block_delta' && j.delta){
      var d = j.delta;
      if(d.type === 'text_delta' && d.text){ textBlock().text += d.text; }
      else if(d.type === 'thinking_delta' && d.thinking){ thinkBlock().text += d.thinking; }
      else if(d.type === 'input_json_delta' && d.partial_json != null){
        // idx[index] 可能不存在：content_block_start 丢失/类型非 tool_use/在途流被截断
        var tb = idx[j.index];
        if(!tb){ for(var k = blocks.length-1; k >= 0; k--){ if(blocks[k].type === 'tool'){ tb = blocks[k]; break; } } }
        if(!tb){ tb = {type:'tool', name:'tool_use', input:''}; blocks.push(tb); curText = null; curThink = null; }
        tb.input += d.partial_json;
      }
      return;
    }
    // 扁平 text_delta / thinking_delta（部分上游不包 content_block_delta，直接发 delta 事件）
    if(j.type === 'text_delta' && j.text != null){ textBlock().text += j.text; return; }
    if(j.type === 'thinking_delta' && j.thinking != null){ thinkBlock().text += j.thinking; return; }
    // 扁平 input_json_delta（部分上游不包 content_block_delta，直接发 input_json_delta 事件）
    if(j.type === 'input_json_delta' && j.partial_json != null){
      var tb = idx[j.index];
      if(!tb){
        for(var k = blocks.length-1; k >= 0; k--){ if(blocks[k].type === 'tool'){ tb = blocks[k]; break; } }
      }
      if(!tb){ tb = {type:'tool', name:'tool_use', input:''}; blocks.push(tb); curText = null; curThink = null; }
      tb.input += j.partial_json;
      return;
    }
    // 兜底：通用 delta（非 Anthropic 标准事件结构的流）
    if(j.delta){
      if(j.delta.text) textBlock().text += j.delta.text;
      else if(j.delta.thinking) thinkBlock().text += j.delta.thinking;
      else if(j.delta.content) textBlock().text += j.delta.content;
      else if(j.delta.reasoning_content) thinkBlock().text += j.delta.reasoning_content;
      return;
    }
    // OpenAI 风格
    if(j.choices && j.choices[0] && j.choices[0].delta){
      var dd = j.choices[0].delta;
      if(dd.content) textBlock().text += dd.content;
      else if(dd.reasoning_content) thinkBlock().text += dd.reasoning_content;
    }
  });
  // 非流式 JSON 兜底：无 data: 行（非 SSE）时，解析整个 body 为非流式响应。
  // 分类器等请求常返回非流式 JSON（stream:false 或上游偶发不流式）。
  if(blocks.length === 0){
    try {
      var nj = JSON.parse(raw.trim());
      if(Array.isArray(nj.content)){
        // Anthropic 非流式：{content:[{type:'text'|'thinking'|'tool_use'|'server_tool_use'|'web_search_tool_result'|'redacted_thinking'}]}
        // 独立搜索子代理常走非流式（stream:false），服务端工具块必须和流式一样渲染，否则搜索内容整块消失。
        nj.content.forEach(function(c){
          if(c.type === 'text' && c.text) blocks.push({type:'text', text:c.text});
          else if(c.type === 'thinking' && c.thinking) blocks.push({type:'think', text:c.thinking});
          else if(c.type === 'tool_use' || c.type === 'server_tool_use') blocks.push({type:'tool', name:c.name||c.type, input: JSON.stringify(c.input||{})});
          else if(c.type === 'web_search_tool_result') blocks.push(searchBlock(c.content));
          else if(c.type === 'redacted_thinking') blocks.push({type:'think', text:'[已编辑思考（加密）]'});
        });
      } else if(nj.choices && nj.choices[0] && nj.choices[0].message){
        // OpenAI 非流式：{choices:[{message:{content, reasoning_content}}]}
        var mc = nj.choices[0].message;
        if(mc.reasoning_content) blocks.push({type:'think', text:mc.reasoning_content});
        if(mc.content) blocks.push({type:'text', text: typeof mc.content === 'string' ? mc.content : JSON.stringify(mc.content)});
      } else if(nj.object === 'response' && Array.isArray(nj.output)){
        // Responses 非流式（透传客户端 stream:false）：{object:'response', output:[...]}
        renderResponsesOutput(nj.output);
        if(nj.error && nj.error.message) blocks.push({type:'error', msg: nj.error.message});
      } else if(nj.error && nj.error.message){
        blocks.push({type:'error', msg: nj.error.message});
      }
    } catch(e) {}
  }
  var html = '';
  blocks.forEach(function(b){
    if(b.type === 'text') html += '<div class="ss-text">'+esc(b.text)+'</div>';
    else if(b.type === 'think') html += '<div class="ss-think">'+esc(b.text)+'</div>';
    else if(b.type === 'tool') html += '<div class="ss-tool">🔧 <b>'+esc(b.name)+'</b> <code>'+esc(b.input)+'</code></div>';
    else if(b.type === 'error') html += '<div class="ss-error">⛔ <b>错误</b> '+esc(b.msg)+'</div>';
    else if(b.type === 'search'){
      var rs = Array.isArray(b.results) ? b.results : [];
      var q = b.query ? ' <code>'+esc(b.query)+'</code>' : ''; // Responses web_search_call 带查询词
      var items = rs.map(function(r){ return '<div>· '+esc(r.title||'')+' <span class="ss-url">'+esc(r.url||'')+'</span></div>'; }).join('');
      html += '<div class="ss-search">🔍 搜索结果'+q+' ('+rs.length+')'+items+'</div>';
    }
  });
  return html;
}
// 查看区按钮/标签可见性：看请求体仅手选单流时出现；下载按钮以服务端下发的 fullStore（恒真）为准；
// 交互式JSON 不要求完整副本——能浏览的内容就能成树。
// 该流数据残缺时下载按钮置灰带悬停提示：
// 请求体被截断（rt）的不能当完整版下载，无完整输出副本（!hf）的不能下载输出。
function updateFlightViewChrome(){
  var whatBtn = document.getElementById('flightViewWhatBtn');
  var sideBtn = document.getElementById('flightViewSideBtn');
  var sideNote = document.getElementById('flightViewSideNote');
  var dlBtn = document.getElementById('flightViewDlBtn');
  var dlOutBtn = document.getElementById('flightViewDlOutBtn');
  var treeBtn = document.getElementById('flightViewTreeBtn');
  var rawBtn = document.getElementById('flightViewRawBtn');
  var fl = flightFlags[selectedFlight] || {};
  var down = flightViewSide==='down';
  if(selectedFlight){
    whatBtn.style.display = '';
    whatBtn.textContent = flightViewWhat==='req' ? '看输出[渲染]' : (flightViewWhat==='resp' ? '看输出[流式原始]' : (flightViewWhat==='raw' ? '看输出[非流式]' : '看请求体'));
    sideBtn.style.display = '';
    sideBtn.textContent = down ? '链路:下游<->代理' : '链路:代理<->上游'; // ASCII 箭头：↔ 在按钮上会走 emoji 字体，挤且丑
    // 类型标签带链路侧后缀：请求体[代理→上游] / 输出[上游→代理] / 请求体[下游→代理] / 输出[代理→下游]
    var kind = flightViewWhat==='req' ? '请求体' : (flightViewWhat==='resp' ? '输出[渲染]' : (flightViewWhat==='raw' ? '输出[流式原始]' : '输出[非流式]'));
    kind += down ? (flightViewWhat==='req' ? '[下游→代理]' : '[代理→下游]') : (flightViewWhat==='req' ? '[代理→上游]' : '[上游→代理]');
    document.getElementById('flightViewKind').textContent = kind;
    dlBtn.style.display = fullStoreOn ? '' : 'none';
    dlBtn.disabled = down ? fl.rdt === true : fl.rt === true;
    dlBtn.title = dlBtn.disabled ? '该流请求体只剩截断版（前 256KB），完整版未记录或已清空' : '';
    dlOutBtn.style.display = fullStoreOn ? '' : 'none';
    dlOutBtn.disabled = down ? fl.hfd === false : fl.hf === false;
    dlOutBtn.title = dlOutBtn.disabled ? '该流未记录完整输出（无透传内容）' : '';
    treeBtn.style.display = ''; // 四态都可交互看树，不要求完整副本：该侧有完整副本优先拉完整版，否则对手头浏览内容（前 256KB）成树；非流式态对组装结果成树
    rawBtn.style.display = 'none'; // 单流四态循环已含 渲染/流式原始，解析/原始切换按钮只留给 grid 多流自动跟踪
    treeBtn.textContent = flightViewTree ? '退出交互' : '交互式JSON';
  } else {
    whatBtn.style.display = 'none';
    sideBtn.style.display = 'none';
    sideNote.textContent = '';
    dlBtn.style.display = 'none';
    dlOutBtn.style.display = 'none';
    treeBtn.style.display = 'none';
    rawBtn.style.display = ''; // 无手选（grid 多流）时 显示原始/解析 仍可用
    document.getElementById('flightViewKind').textContent = '输出';
  }
  document.getElementById('flightViewClose').style.display = selectedFlight ? '' : 'none';
}

// 查看区的空闲态：查看区始终占位，没有可看的内容时显示一句提示而不是收起，
// 这样它的高度、以及上方在途流和下方完成列表的位置都不会因选中/取消而跳动。
function viewerIdle(title, msg){
  document.getElementById('flightViewTitle').textContent = title;
  document.getElementById('flightViewId').textContent = '';
  document.getElementById('flightViewKind').textContent = '输出';
  var fv = document.getElementById('flightView');
  fv.classList.remove('gridMode');
  fv.style.display = 'block';
  fv.style.gridTemplateColumns = '';
  fv.style.whiteSpace = 'pre-wrap';
  fv.style.wordBreak = 'break-all';
  fv.innerHTML = '<span class="ss-placeholder">'+msg+'</span>';
  updateFlightViewChrome();
  document.getElementById('flightViewRawBtn').style.display = 'none'; // 没有内容可切解析/原始
}
// 请求体渲染：解析=JSON 美化（非完整 JSON 退回原文并注明），原始=逐字原文。
// 显示永远只给前 256KB：服务端存完整体，显示截断、完整体走下载。
// rt（服务端下发）= 该流请求体只剩截断版：被 purge 截回的流不再提示「下载获取完整」。
function renderReqBody(){
  var fv = document.getElementById('flightView');
  var full = lastReqRaw;
  var rt = (flightViewSide==='down' ? (flightFlags[selectedFlight]||{}).rdt : (flightFlags[selectedFlight]||{}).rt) === true; // 截断标记按当前链路侧取
  var overCap = new TextEncoder().encode(full).length >= 262144;
  var note = '';
  if(rt) note = '（请求体超长，仅保留前 256KB）\n';
  else if(overCap) note = fullStoreOn ? '（仅显示前 256KB，点「下载请求体」获取完整）\n' : '（请求体超长，仅保留前 256KB）\n';
  var disp;
  if(flightViewRaw){ disp = full; }
  else {
    try{ disp = JSON.stringify(JSON.parse(full), null, 2); }
    catch(e){ disp = (rt ? '' : '（请求体非完整 JSON，按原文显示）\n') + full; }
  }
  if(fullStoreOn && !rt && disp.length > 262144) disp = disp.slice(0, 262144);
  fv.textContent = note + disp;
}
// renderRespFromLastRaw 用 lastRaw 重渲染输出视图（切状态/退出交互树/切链路侧时用）：渲染=解析成可读文本，流式原始=逐字原文，非流式=组装成最终结构。
function renderRespFromLastRaw(){
  var fv = document.getElementById('flightView');
  if(lastRaw === ''){
    fv.textContent = flightEnded ? '（该流无透传内容：失败/重试用尽/非流式）' : '加载中…';
  } else if(flightViewWhat==='asm'){ fv.textContent = assembledOutputText(lastRaw); }
  else if(flightViewWhat==='raw'){ fv.textContent = lastRaw; }
  else { var h = parseSSEHTML(lastRaw); fv.innerHTML = h || '<span class="ss-empty">（未解析出内容，切到 输出[流式原始] 查看）</span>'; }
}
// ---- 交互式 JSON 树：树根第一层默认展开，更深层点击键名行懒展开（子节点展开时才构建，大 JSON 不一次卡死）----
// jtPrimitiveHTML 渲染标量值（字符串带引号转义，null/数字/布尔着色）。
function jtPrimitiveHTML(v){
  if(v === null) return '<span class="jt-null">null</span>';
  if(typeof v === 'string') return '<span class="jt-str">'+esc(JSON.stringify(v))+'</span>';
  if(typeof v === 'number') return '<span class="jt-num">'+v+'</span>';
  if(typeof v === 'boolean') return '<span class="jt-bool">'+v+'</span>';
  return esc(String(v));
}
// jtNode 构建一个键值对行：容器（对象/数组）默认折叠成 {N 键}/[N 项] 摘要，点击展开时
// 懒构建子行、再点折叠回摘要；空容器与标量直接内联不可点。数组项的 key 传下标数字。
function jtNode(key, value){
  var line = document.createElement('div');
  line.className = 'jt-line';
  var keyHtml = key===null ? '' : '<span class="jt-key">'+esc(JSON.stringify(key))+'</span>: ';
  var isObj = value!==null && typeof value==='object';
  if(!isObj){
    line.innerHTML = '<span class="jt-arrow"></span>'+keyHtml+jtPrimitiveHTML(value);
    return line;
  }
  var isArr = Array.isArray(value);
  var keys = isArr ? value.map(function(_,i){return i;}) : Object.keys(value);
  var open = isArr?'[':'{', close = isArr?']':'}';
  if(keys.length===0){
    line.innerHTML = '<span class="jt-arrow"></span>'+keyHtml+open+close;
    return line;
  }
  var head = document.createElement('span');
  head.className = 'jt-head';
  var summary = '<span class="jt-arrow">▶</span>'+keyHtml+open+' <span class="jt-count">'+keys.length+(isArr?' 项':' 键')+'</span> '+close;
  head.innerHTML = summary;
  line.appendChild(head);
  var kids = null; // 展开后才构建的子节点容器；折叠时销毁
  head.onclick = function(){
    if(kids){
      kids.remove();
      kids = null;
      head.innerHTML = summary;
      return;
    }
    kids = document.createElement('div');
    kids.className = 'jt-kids';
    keys.forEach(function(k){ kids.appendChild(jtNode(k, value[k])); });
    var tail = document.createElement('div');
    tail.className = 'jt-line';
    tail.innerHTML = '<span class="jt-arrow"></span>'+close;
    kids.appendChild(tail);
    line.appendChild(kids);
    head.innerHTML = '<span class="jt-arrow">▼</span>'+keyHtml+open;
  };
  return line;
}
// jsonTreeRoot 用整值构建树根（根无 key）；第一层默认展开：构建后触发一次根头点击走原懒展开路径，
// 子容器仍是折叠摘要、更深一层照常点键懒构建；标量/空容器根没有 .jt-head 可点，原样内联。
function jsonTreeRoot(value){
  var root = document.createElement('div');
  var line = jtNode(null, value);
  root.appendChild(line);
  var head = line.querySelector('.jt-head');
  if(head) head.onclick(); // 第一层默认展开
  return root;
}
// sseToJSONArray 把 SSE 原文解析成 [{event, data}, ...] 供交互式树查看；
// data 非 JSON 时保留原文行；全为注释/空块时返回空数组（表示不像 SSE）。
function sseToJSONArray(raw){
  var out = [];
  raw.split(/\r?\n\r?\n/).forEach(function(block){
    var ev = null, datas = [];
    block.split(/\r?\n/).forEach(function(l){
      if(l.indexOf('event:')===0) ev = l.slice(6).trim();
      else if(l.indexOf('data:')===0) datas.push(l.slice(5).trim());
    });
    if(ev===null && !datas.length) return;
    var d = datas.join('\n');
    try{ d = JSON.parse(d); }catch(e){}
    out.push({event: ev, data: d});
  });
  return out;
}
// assembledOutputText 渲染 输出[非流式]：整体 JSON（非流式上游/重建回传）直接美化；SSE 事件流组装成最终结构
// （Anthropic 流按 message_start 骨架 + delta 累加组装，Responses 流取 response.completed 的 response 对象）；
// 流未完整到达时顶部注明是部分快照；两种格式都不像时提示切回 输出[流式原始]。
function assembledOutputText(raw){
  try{ return JSON.stringify(JSON.parse(raw), null, 2); }catch(e){}
  var r = assembleSSEToObject(raw);
  if(!r) return '（无法整理：输出不是 JSON 也不是可识别的 SSE 事件流；切回 输出[流式原始] 查看）';
  return (r.complete ? '' : '（流未完整到达，以下是已到部分的整理）\n') + JSON.stringify(r.obj, null, 2);
}
// assembleSSEToObject 把 SSE 原文整理成最终响应对象（规则同服务端 collectStreamToJSON）：Anthropic 事件流 =
// message_start 骨架 + content_block_start/delta 按 index 累加（text/thinking/signature/input_json）+ message_delta
// 合并 stop_reason/usage，message_stop 标记完整；Responses 事件流 = response.completed/failed/incomplete 的
// response 对象，在途则 response.created 壳 + 已到 output_item.done 项。返回 {obj, complete}；不像两种格式返回 null。
function assembleSSEToObject(raw){
  var evs = sseToJSONArray(raw);
  if(!evs.length) return null;
  var isResp = false;
  for(var i=0;i<evs.length;i++){
    var t0 = evs[i].event || (evs[i].data && evs[i].data.type) || '';
    if(typeof t0 === 'string' && t0.indexOf('response.')===0){ isResp = true; break; }
  }
  if(isResp){
    var resp = null, complete = false, items = [];
    evs.forEach(function(e){
      var d = e.data; if(!d || typeof d !== 'object') return;
      var t = e.event || d.type || '';
      if((t==='response.completed'||t==='response.failed'||t==='response.incomplete') && d.response){ resp = d.response; complete = true; }
      else if((t==='response.created'||t==='response.in_progress') && d.response && !resp){ resp = d.response; }
      else if(t==='response.output_item.done' && d.item){ items.push({i: d.output_index, item: d.item}); }
    });
    if(!resp) return null;
    if(!complete && items.length){
      resp = JSON.parse(JSON.stringify(resp));
      items.sort(function(a,b){ return a.i-b.i; });
      resp.output = items.map(function(x){ return x.item; });
    }
    return {obj: resp, complete: complete};
  }
  var msg = null, blocks = {}, usage = null, stopped = false;
  evs.forEach(function(e){
    var d = e.data; if(!d || typeof d !== 'object') return;
    var t = d.type || e.event || '';
    if(t==='message_start' && d.message){ msg = d.message; if(d.message.usage) usage = d.message.usage; }
    else if(t==='content_block_start'){ blocks[d.index] = JSON.parse(JSON.stringify(d.content_block || {})); }
    else if(t==='content_block_delta' && blocks[d.index]){
      var b = blocks[d.index], dt = d.delta || {};
      if(dt.type==='text_delta') b.text = (b.text||'') + (dt.text||'');
      else if(dt.type==='thinking_delta') b.thinking = (b.thinking||'') + (dt.thinking||'');
      else if(dt.type==='signature_delta') b.signature = (b.signature||'') + (dt.signature||'');
      else if(dt.type==='input_json_delta') b._pj = (b._pj||'') + (dt.partial_json||'');
    }
    else if(t==='message_delta'){
      if(msg && d.delta) Object.keys(d.delta).forEach(function(k){ msg[k] = d.delta[k]; });
      if(d.usage){ usage = usage || {}; Object.keys(d.usage).forEach(function(k){ usage[k] = d.usage[k]; }); }
    }
    else if(t==='message_stop'){ stopped = true; }
  });
  if(!msg) return null;
  msg = JSON.parse(JSON.stringify(msg));
  msg.content = Object.keys(blocks).map(function(k){ return +k; }).sort(function(a,b){ return a-b; }).map(function(i){
    var b = blocks[i];
    if(b._pj !== undefined){ try{ b.input = JSON.parse(b._pj); }catch(e){ b.input = b._pj; } delete b._pj; }
    return b;
  });
  if(usage) msg.usage = usage;
  return {obj: msg, complete: stopped};
}
// 点击在途流/完成流行：切到单流模式（保持 autoTrack 勾选，由 selectedFlight 优先决定显示），显示该流。
function selectFlight(id){
  // 手选单流：不取消 autoTrack 勾选（点行查看时勾选保持），
  // 仅设 selectedFlight 让轮询切到单流分支；autoTrack 重新勾选时再清手选回 grid。
  selectedFlight = id;
  flightEnded = false;
  lastRaw = '';
  flightViewWhat = 'resp'; // 新手选默认看输出；请求体点「看请求体」再拉
  lastReqRaw = '';
  flightViewSide = 'up'; // 双链路默认 代理↔上游 侧；点「链路」按钮切 下游↔代理 侧
  flightViewTree = false;
  flightViewTreeManual = false;
  document.getElementById('flightViewSideNote').textContent = '';
  var fv = document.getElementById('flightView');
  fv.classList.remove('gridMode');
  fv.innerHTML = '';
  fv.style.display = 'block';
  fv.style.gridTemplateColumns = '';
  fv.style.whiteSpace = 'pre-wrap';
  fv.style.wordBreak = 'break-all';
  fv.textContent = '加载中…';
  document.getElementById('flightViewTitle').textContent = '输出查看';
  document.getElementById('flightViewId').textContent = '#'+id + (flightFlags[id]&&flightFlags[id].lst?'<-'+flightFlags[id].lst:'');
  updateFlightViewChrome();
}
// 「状态码」列的在途形态：转发阶段显示状态码，其余阶段显示中文进度。
// 路由原因（pattern / 分类器 / fast / 多模态 / 搜索）不在这里重复：命中哪个路由规则已经由
// model 列前面的 [Pattern] / [分类器] 前缀标出，这里再跟一个 ·pattern 只是噪音。
// 尝试次数读在「结束」列，这里同样不重复。
// stage: 0=请求 1=路由 2=尝试N(等待首字节) 3=转发(显示状态码)
function flightStatus(f){
  if(f.stage===3) return f.status?f.status:'响应';
  if(f.stage===2) return '等待';
  if(f.stage===1) return '路由';
  return '请求';
}
// 合并「流」表的一行。live=true 是还没结束的在途流：状态灯折进 # 列、token 与字节实时，
// 「总时间」是到现在的累计耗时，结束列显示 [尝试N]（还没有字节返回）或琥珀色 [在途]；
// live=false 是已完成流：各列就是原来的完成表。
// 两态共用同一套 11 列，所以行在两种形态之间切换时列宽不会跳动。
// 状态灯用固定 16px 的槽位，所以在途行的灯和完成行的空位都占同样宽度，# 数字始终左对齐。
function lampCell(f, live){
  var slot = '<span style="display:inline-block;width:16px">' + (live ? flightDot(f) : '') + '</span>';
  var num = '<span class="numlink" title="点击查看该流系列（含所有前置流）的缓存命中明细" onclick="event.stopPropagation();showLineageModal('+f.id+')">#' + f.id + lastTag(f) + '</span>';
  return '<td>' + slot + num + '</td>';
}
// 「总时间」列：完成的流是总耗时，在途的流是从收到请求到现在的累计耗时（都由服务端格式化）。
function timeCell(f){
  return '<td>' + (f.total || '-') + '</td>';
}
function streamRow(f, live){
  var cells = lampCell(f, live);
  cells += live ? modelCell(f) : modelCell(Object.assign({}, f, {stripped:0}));
  cells += apiCell(f.translated,f.think,f.thinkFrom,f.thinkTo);
  cells += tokensCell(f.tokens, f.bytes);
  cells += timeCell(f);
  if(live){
    cells += '<td>'+flightStatus(f)+'</td>';
    cells += '<td>-</td><td>'+(f.cacheAge||'-')+'</td><td>-</td><td>-</td>';
    // 结束列：还没有任何字节发回客户端时显示当前归属的尝试次数；有一个字返回后就是 [在途]。
    if(f.bytes > 0){
      cells += '<td><span style="color:#d7ba7d">[在途]</span></td>';
    } else {
      cells += '<td><span style="color:#d7ba7d">[尝试' + (f.attempt||1) + ']</span></td>';
    }
  } else {
    cells += '<td>'+(f.gaveUp?'[重试尽]':(f.status?(f.status===200?'200':'['+f.status+']'):'-'))
      + (f.attempts>1?'<span style="color:#d7ba7d">[重试'+(f.attempts-1)+'次]</span>':'')
      + (f.noStop?'<span style="color:#f48771">[无stop]</span>':'')
      + (f.searchGuard?'<span style="color:#f48771">[空搜]</span>':'')+'</td>';
    cells += '<td>'+(f.hitRate||'-')+(f.stripped>0?'<span style="color:#f48771">[剥'+f.stripped+']</span>':'')+'</td>';
    cells += '<td>'+(f.cacheAge ? (f.cacheAgeFinal ? '<span style="color:#777">'+f.cacheAge+'</span>' : f.cacheAge) : '-')+'</td>';
    cells += '<td>'+(f.firstByte||'-')+'</td>';
    cells += '<td>'+(f.tps||'-')+'</td>';
    cells += '<td>'+f.ended+'</td>';
  }
  return '<tr class="'+(live?'inflight':'finished')+'" style="cursor:pointer" onclick="selectFlight('+f.id+')">'+cells+'</tr>';
}
// 合并表的渲染入口：在途行按 id 升序在前、完成行按 id 降序接在后面。
// 服务端两个列表各自已是「最新在前」的语义，这里按 id 倒序统一排序，保证在途行永远浮在最上面
// （在途流的 id 一定比已完成的大），流一结束就滑到完成区的位置，行不会突然消失。
function renderStreams(live, done){
  var rows = [];
  live.slice().sort(function(a,b){ return b.id-a.id; }).forEach(function(f){ rows.push(streamRow(f, true)); });
  done.slice().sort(function(a,b){ return b.id-a.id; }).forEach(function(f){ rows.push(streamRow(f, false)); });
  flightsBody.innerHTML = rows.join('');
  var sc = document.getElementById('streamsCount');
  // 计数写在表格标题上（标题在滚动区外，永远可见）：分别给出在途/完成，再给出合计，
  // 避免只看得到一屏行数时误以为「保留完成流 N」把在途也算进了额度。
  if(sc) sc.textContent = '· 在途 ' + live.length + ' · 完成 ' + done.length + ' · 共 ' + (live.length + done.length) + ' 行';
}
// 路由原因的中文标签已不再用于「状态码」列（只保留 model 列的 [Pattern] 等前缀，见 routeTag）。
function fmtNum(n){
  if(n<1000) return ''+n;
  if(n<1000000) return (n/1000).toFixed(1)+'k';
  return (n/1000000).toFixed(2)+'M';
}
function card(k,v,t){ return '<div class="card"'+(t?' title="'+escAttr(t)+'"':'')+'><div class="k">'+k+'</div><div class="v">'+v+'</div></div>'; }

// 系统代理提示的「×」：立刻隐藏，并让服务端记住本次运行不再显示（重启后重新检测）
function dismissProxyNote(){
  document.getElementById('proxyNote').style.display = 'none';
  fetch('/__hijackdismiss',{method:'POST'}).catch(()=>{});
}
// 配置未生效横幅的「去配置页修复」：直接切到配置标签，文件原文已在编辑器里，改完保存即重载
function openConfigTab(){
  const tab = document.querySelector('.tab[data-tab="config"]');
  if(tab) tab.click();
}
async function poll(){
  try{
    const r = await fetch('/__logs/data',{cache:'no-store'});
    const d = await r.json();
    // 储存完整结构体恒为开启（服务端默认开启，开关已移除），下载按钮始终可用
    fullStoreOn = !!d.fullStore;
    // 状态灯（宽度已锁定：文字长短不影响这一行后面的控件位置）
    stEl.className = 'st ' + (d.active>0?'active':d.waiting>0?'wait':'idle');
    stEl.style.width = statusSlot;
    stEl.textContent = d.active>0?'🟢 流式中':d.waiting>0?'🟡 等待首字节':'⚪ 空闲';
    document.getElementById('curCfg').textContent = d.currentCfg ? ('配置: '+d.currentCfg) : '';
    // 配置未生效：红色横幅常驻（不可关闭），并给出跳到配置页修复的入口
    const cfgNote = document.getElementById('cfgErrorNote');
    if(d.configError){
      document.getElementById('cfgErrorText').textContent = d.configError;
      cfgNote.style.display = '';
    } else {
      cfgNote.style.display = 'none';
    }
    // 系统代理提示：状态页顶部的一行小字，点 × 后本次运行不再显示（内存标记，不写盘）
    const proxyNote = document.getElementById('proxyNote');
    if(d.hijackRisk){
      document.getElementById('proxyNoteAddr').textContent = d.hijackDetail || '';
      proxyNote.style.display = '';
    } else {
      proxyNote.style.display = 'none';
    }
    // 统计卡片
    cardsEl.innerHTML =
      card('活跃/等待', d.active + ' / ' + d.waiting) +
      card('发给上游', fmtBytes(d.bytesUp)) + card('上游返回', fmtBytes(d.bytesDown)) +
      '<div class="card" id="cacheCard" style="cursor:pointer"><div class="k">缓存命中</div><div class="v">'+cacheHitPct(d.cacheRead, d.inputTokens, d.cacheCreation)+'</div></div>' + card('输入（未命中）', fmtNum(d.inputTokens), '未命中缓存的新鲜输入 token（中断的流不计入）；总输入 = 未命中 + 缓存读取 + 缓存写入，与各流 token 列「入」同构成') +
      card('输出', fmtNum(d.outputTokens)) + '<div class="card" id="retryCard" style="cursor:pointer"><div class="k">重试</div><div class="v">'+d.retries+'</div></div>' +
      '<div class="card" id="clsCard" style="cursor:pointer"><div class="k">分类器</div><div class="v">'+d.classifiers+'</div></div>' + card('首字', (d.avgFirstByte/1000).toFixed(2)+'s') +
      card('tok/s', d.tps.toFixed(1));
    // 缓存命中明细：缓存最新 modelStats / cacheObs / 分类器双计数，tooltip/modal 打开时实时刷新
    latestModelStats = d.modelStats || [];
    latestCacheObs = d.cacheObs || [];
    latestHeat = d.heat || []; latestHeatBase = d.heatBase || 0; // 活跃度热图缓存，弹窗打开时渲染
    latestClsHits = d.classifiers || 0;
    latestClsNoThink = d.classifierNoThink || 0;
    latestClsHitsCC = d.classifiersCC || 0;
    latestClsHitsCodex = d.classifiersCodex || 0;
    latestClsHitsGrok = d.classifiersGrok || 0;
    latestClsRwCC = d.classifierRewritesCC || 0;
    latestClsRwCodex = d.classifierRewritesCodex || 0;
    latestClsRwGrok = d.classifierRewritesGrok || 0;
    if(document.getElementById('cacheTip').style.display !== 'none') refreshCacheTip();
    if(document.getElementById('retryTip').style.display !== 'none') refreshRetryTip();
    if(document.getElementById('retryModal').style.display !== 'none') refreshRetryModal();
    if(document.getElementById('clsTip').style.display !== 'none') refreshClsTip();
    if(document.getElementById('clsModal').style.display !== 'none') refreshClsModal();
    // 在途流
    const fs = d.flights || [];
    fs.forEach(function(f){ flightFlags[f.id] = {rt:!!f.reqTrunc, hf:!!f.hasFull, rd:!!f.reqDown, sd:!!f.respDown, rdt:!!f.reqDownTrunc, hfd:!!f.hasFullDown, lst:f.last||0}; });
    // 在途流输出查看：手选单流优先，否则自动跟踪 grid，否则占位提示。查看区永远占位（不隐藏），
    // 高度由布局固定，所以选中/切换/流结束都不会推动上方表格或下方的完成列表。
    var fv = document.getElementById('flightView');
    if(selectedFlight){
      // 手选单流模式（点表格行触发，优先于自动跟踪；autoTrack 勾选状态保持）
      document.getElementById('flightViewTitle').textContent = '输出查看';
      document.getElementById('flightViewId').textContent = '#'+selectedFlight + (flightFlags[selectedFlight]&&flightFlags[selectedFlight].lst?'<-'+flightFlags[selectedFlight].lst:'');
      fv.classList.remove('gridMode');
      fv.style.display = 'block';
      fv.style.gridTemplateColumns = '';
      fv.style.whiteSpace = 'pre-wrap';
      fv.style.wordBreak = 'break-all';
      updateFlightViewChrome();
      if(!flightEnded && flightViewWhat!=='req' && !flightViewTree){ // req 模式/交互树看的是静态内容，不拉流；输出三态（渲染/流式原始/非流式）都随 poll 刷新
        try{
          const fr = await fetch('/__flight?id='+selectedFlight+'&side='+flightViewSide,{cache:'no-store'});
          if(fr.ok){
            // 缺侧回退提示：服务端实际返回侧与请求侧不一致时（该侧无记录）在链路按钮旁提示
            document.getElementById('flightViewSideNote').textContent = (fr.headers.get('X-Proxy429-Side')||'up') !== flightViewSide ? '（该侧无记录，显示另一侧）' : '';
            const atBottom = fv.scrollTop + fv.clientHeight >= fv.scrollHeight - 2;
            lastRaw = await fr.text();
            if(lastRaw === ''){
              fv.textContent = '（该流无透传内容：失败/重试用尽/非流式）';
            } else {
              if(flightViewWhat==='asm'){ fv.textContent = assembledOutputText(lastRaw); }
              else if(flightViewWhat==='raw'){ fv.textContent = lastRaw; } else { var h = parseSSEHTML(lastRaw); fv.innerHTML = h || '<span class="ss-empty">（未解析出内容，切到 输出[流式原始] 查看）</span>'; }
            }
            if(atBottom) fv.scrollTop = fv.scrollHeight; // 用户滚到底则跟随，否则不动
            // 完成流（不在在途列表）内容是静态快照，拉一次即可，停止重复拉取。
            if(!fs.some(function(x){return x.id===selectedFlight;})) flightEnded = true;
          } else if(fr.status === 404){
            flightEnded = true;
            document.getElementById('flightViewSideNote').textContent = '';
            var endDiv = document.createElement('div');
            endDiv.className = 'ss-empty';
            endDiv.textContent = '-- 流已结束 --';
            fv.appendChild(endDiv);
          }
        }catch(e){}
      }
    } else if(autoTrack){
      // 自动跟踪：在途流并排 grid（1 个则单列全宽，N 个则 1×N 左右排列）
      // 最多显示 maxFlights 个（最新 N 个），防止太多太细
      updateFlightViewChrome();
      var show = fs.slice(-maxFlights);
      if(show.length > 0){
        document.getElementById('flightViewTitle').textContent = '在途流预览';
        document.getElementById('flightViewId').textContent = show.length+' 个在途流';
        // gridMode 让外框不滚、每格自己滚：整个输出区最多每格一根滚动条，不会出现外框+格子的嵌套两根。
        fv.classList.add('gridMode');
        fv.style.display = 'grid';
        fv.style.gridTemplateColumns = 'repeat('+show.length+', 1fr)';
        fv.style.whiteSpace = ''; // 清掉单流模式留下的 pre-wrap，格子的换行由 .cellPre 自己管
        fv.style.wordBreak = '';
        // 移除不在显示范围内的 cell（已结束或超出最多个数）
        Array.from(fv.children).forEach(function(cell){
          if(!show.some(function(f){return String(f.id)===cell.dataset.id;})){
            delete autoRaws[cell.dataset.id];
            cell.remove();
          }
        });
        // 新增 cell
        show.forEach(function(f){
          if(!fv.querySelector('[data-id="'+f.id+'"]')){
            var cell = document.createElement('div');
            cell.dataset.id = f.id;
            // 格子高度由 gridMode 撑满查看区，cellPre 高度自适应并自己滚动（样式在 CSS 里，不写 max-height）。
            cell.innerHTML = '<div style="color:#9a9a9a;margin-bottom:2px;flex:0 0 auto">流 #'+f.id+lastTag(f)+' '+(f.model||'')+'</div><pre class="cellPre">加载中…</pre>';
            fv.appendChild(cell);
            var np = cell.querySelector('.cellPre');
            np.dataset.stick = '1'; // 默认跟踪底部；用户手动上滚后才停止跟随
            np.addEventListener('scroll', function(){
              np.dataset.stick = (np.scrollTop + np.clientHeight >= np.scrollHeight - 2) ? '1' : '0';
            });
          }
        });
        // 拉取每个在途流内容（独立更新各自 cell）
        show.forEach(function(f){
          fetch('/__flight?id='+f.id,{cache:'no-store'}).then(function(r){return r.ok?r.text():null;}).then(function(raw){
            if(raw===null) return;
            autoRaws[f.id] = raw;
            var pre = fv.querySelector('[data-id="'+f.id+'"] .cellPre');
            if(pre){
              if(flightViewRaw){ pre.textContent = raw; } else { var h = parseSSEHTML(raw); pre.innerHTML = h || '<span class="ss-empty">（未解析出内容，点「显示原始」查看）</span>'; }
              if(pre.dataset.stick === '1') pre.scrollTop = pre.scrollHeight;
            }
          }).catch(function(){});
        });
      } else {
        viewerIdle('在途流预览', '暂无在途流。');
      }
    } else {
      // 未勾选自动跟踪，也无手选：显示占位提示（查看区不隐藏，位置保持）
      viewerIdle('输出查看', '点击上方任意一行查看该流的内容。');
    }
    // 合并的「流」表：在途 + 最近完成，按 id 倒序一张表（在途行天然在最上面）。
    // 所有列都在这里渲染；在途行没有的字段留 '-'，结束列显示琥珀色 [在途]。
    try{
      const rf = await fetch('/__recentflights',{cache:'no-store'});
      if(rf.ok){
        const rfd = await rf.json();
        (rfd.list||[]).forEach(function(f){ flightFlags[f.id] = {rt:!!f.reqTrunc, hf:!!f.hasFull, rd:!!f.reqDown, sd:!!f.respDown, rdt:!!f.reqDownTrunc, hfd:!!f.hasFullDown, lst:f.last||0}; });
        renderStreams(fs, rfd.list||[]);
      } else {
        renderStreams(fs, []);
      }
    }catch(e){ renderStreams(fs, []); }
    // 缓存命中弹窗打开时随轮询实时刷新：全局弹窗重算累计；流系列弹窗重新拉 /__lineage（在途流用量随之更新）
    if(document.getElementById('cacheModal').style.display !== 'none'){
      if(cacheModalMode === 'lineage') fetchLineage(cacheModalLineageId); else refreshCacheModal();
    }
    // 回填保留个数（用户正在输入时不覆盖）
    var fcInp = document.getElementById('finishedCapInput');
    if(document.activeElement !== fcInp) fcInp.value = d.finishedCap;
    // 日志
    logEl.textContent = (d.lines||[]).join('\n');
    document.getElementById('count').textContent = d.lines?d.lines.length:0;
    // 日志页自动滚到底（仅日志标签；状态页推流时主窗口不应被拽到底）
    if(stick && document.querySelector('.tab.active').dataset.tab === 'logs') window.scrollTo(0, document.body.scrollHeight);
  }catch(e){
    stEl.className='st dead';
    stEl.style.width=''; // 断开提示更长：放弃定宽，完整显示（此时下面的按钮本来也用不了）
    stEl.textContent='🔴 已断开（代理可能已退出）';
  }
}
poll();
setInterval(poll, 500);

// 配置标签
// fillCfgLists 用 /__configs 的结果填充切换下拉 cfgSelect（全部，当前打勾）。
function fillCfgLists(dc){
  const sel = document.getElementById('cfgSelect');
  sel.innerHTML = (dc.files||[]).map(f => '<option value="'+f+'"'+(f===dc.current?' selected':'')+'>'+f+'</option>').join('');
}

async function loadConfig(){
  try{
    const [r, rc] = await Promise.all([
      fetch('/__config',{cache:'no-store'}),
      fetch('/__configs',{cache:'no-store'})
    ]);
    const d = await r.json();
    document.getElementById('cfgPath').textContent = d.path + (d.exists?'':'（文件不存在，保存将创建）');
    document.getElementById('cfg').value = d.content || '';
    cfgLoaded = true;
    genCodexCmds();
    genGrokCmds();
    genClaudeCmds();
    const dc = await rc.json();
    fillCfgLists(dc);
    lastCfgFiles = JSON.stringify(dc.files);
  }catch(e){
    document.getElementById('cfgMsg').innerHTML = '<span class="err">加载失败: '+e+'</span>';
  }
}

// loadConfigList 只刷新配置文件下拉列表（不覆盖编辑器未保存内容），供配置页轮询/切回时用。
// 列表未变化时跳过重绘，避免下拉闪烁。
function loadConfigList(){
  fetch('/__configs',{cache:'no-store'}).then(r=>r.json()).then(d=>{
    const sig = JSON.stringify(d.files);
    if(sig !== lastCfgFiles){ fillCfgLists(d); lastCfgFiles = sig; }
  }).catch(()=>{});
}

function setMsg(cls, txt){ document.getElementById('cfgMsg').innerHTML = '<span class="'+cls+'">'+txt+'</span>'; }

document.getElementById('saveBtn').onclick = async () => {
  setMsg('', '保存中…');
  try{
    const r = await fetch('/__config',{method:'POST',body:document.getElementById('cfg').value});
    if(r.ok){ setMsg('ok', '已保存并重载'); const d = await r.json().catch(()=>{}); }
    else { const t = await r.text(); setMsg('err', '失败: '+t); }
  }catch(e){ setMsg('err', '失败: '+e); }
};
document.getElementById('reloadBtn').onclick = async () => {
  setMsg('', '重载中…');
  try{
    const r = await fetch('/__reload',{method:'POST'});
    if(r.ok) setMsg('ok','已重载'); else setMsg('err','失败: '+await r.text());
  }catch(e){ setMsg('err','失败: '+e); }
};

// lazyApply 预览：把编辑框当前文本发给服务端，按真实加载规则补默认值后只读展示。
// 预览保留 lazyApply 本身和 $VAR 引用；复制回编辑框再保存即可把默认值固化为显式字段。
document.getElementById('lazyPreviewBtn').onclick = async () => {
  setMsg('', '预览中…');
  try{
    const r = await fetch('/__lazyapply',{method:'POST',body:document.getElementById('cfg').value});
    const t = await r.text();
    if(!r.ok){ setMsg('err', '失败: '+t); return; }
    document.getElementById('lazyPreview').value = t;
    document.getElementById('lazyPreviewBox').style.display = 'block';
    document.getElementById('lazyPreviewMsg').innerHTML = '';
    setMsg('ok', '已按 lazyApply 展开');
  }catch(e){ setMsg('err', '失败: '+e); }
};
document.getElementById('lazyPreviewCopyBtn').onclick = () => {
  document.getElementById('cfg').value = document.getElementById('lazyPreview').value;
  document.getElementById('lazyPreviewMsg').innerHTML = '<span class="ok">已复制到编辑框（尚未保存）</span>';
};
document.getElementById('lazyPreviewCloseBtn').onclick = () => {
  document.getElementById('lazyPreviewBox').style.display = 'none';
};

// ---- 一键配置共享窗口设置：上下文窗口与压缩阈值对三个编程工具都生效 ----
// 每个工具一个默认值；切换工具时只在输入框为空或仍是上一个工具的默认值时替换，手改过的值保留。
const toolWindowDefaults = {codex:{ctx:262144,compact:95}, grok:{ctx:500000,compact:95}, claude:{ctx:262144,compact:95}};
let lastSetupTool = document.getElementById('setupClient').value;
function windowDefaults(tool){ return toolWindowDefaults[tool] || toolWindowDefaults.codex; }
// 输入非法时按 262144/95 填；服务端对越界值是 400 拒绝，不做静默改值
function windowQueryParts(){
  let ctx = parseInt(document.getElementById('setupCtx').value, 10);
  if(!(ctx >= 4096 && ctx <= 2000000)) ctx = 262144;
  let compact = parseInt(document.getElementById('setupCompact').value, 10);
  if(!(compact >= 1 && compact <= 99)) compact = 95;
  return '&ctx=' + ctx + '&compact=' + compact;
}
function regenerateAllSetupCmds(){ genCodexCmds(); genGrokCmds(); genClaudeCmds(); }
function syncWindowDefaultsForTool(tool){
  const d = windowDefaults(tool);
  const pd = windowDefaults(lastSetupTool);
  const ctxEl = document.getElementById('setupCtx');
  const compactEl = document.getElementById('setupCompact');
  if(!ctxEl.value || parseInt(ctxEl.value, 10) === pd.ctx) ctxEl.value = String(d.ctx);
  if(!compactEl.value || parseInt(compactEl.value, 10) === pd.compact) compactEl.value = String(d.compact);
  lastSetupTool = tool;
  regenerateAllSetupCmds();
}
document.getElementById('setupCtx').addEventListener('input', regenerateAllSetupCmds);
document.getElementById('setupCompact').addEventListener('input', regenerateAllSetupCmds);
// ---- Codex 一键命令：按编辑框的 responses_listen 实时生成 ----
// 严禁把模型名字显式写到编程工具的配置里！ This generator only builds a connectivity command:
// no model name, model pin, model catalog or model list is appended to the query string or the script.
// 页面只给两行终端命令，脚本由服务端 /__codexsetup.ps1|sh 按 query 参数（base/ctx/compact/action）烤制下发；
// base 已 encodeURIComponent，ctx/compact/action 是数字或固定字面量。
// responses_listen 为空 = Responses 口未启用：生成区整组置灰，只留「添加该功能」入口。
// 绝不回落默认地址——本机 8081 可能被别的程序占用，Codex 指过去会出莫名错误。
function setCodexUiEnabled(on){
  document.getElementById('codexEnable').style.display = on ? 'none' : '';
  document.getElementById('codexGen').classList.toggle('off', !on);
  if(!on){
    document.getElementById('codexCmdWin').textContent = '（Responses API 未启用：点上方「是，添加并保存」后这里才会生成命令）';
    document.getElementById('codexCmdSh').textContent = '（同上）';
  }
}
// 「是，添加并保存」：在编辑框 JSON 的 "listen" 行后插入 responses_listen，再走既有保存流程
document.getElementById('codexEnableBtn').onclick = () => {
  const ta = document.getElementById('cfg');
  const lines = ta.value.split('\n');
  let idx = lines.findIndex(l => /^\s*"listen"\s*:/.test(l));
  if(idx < 0) idx = lines.findIndex(l => l.indexOf('{') >= 0);
  if(idx < 0){ document.getElementById('codexEnableMsg').innerHTML = '<span class="err">找不到插入位置，请手动在配置 JSON 里加一行 "responses_listen": "127.0.0.1:8081",</span>'; return; }
  const indent = (lines[idx].match(/^\s*/) || [''])[0];
  lines.splice(idx + 1, 0, indent + '"responses_listen": "127.0.0.1:8081",');
  ta.value = lines.join('\n');
  document.getElementById('codexEnableMsg').textContent = '';
  document.getElementById('saveBtn').click();
  genCodexCmds();
  document.getElementById('codexMsg').innerHTML = '<span class="ok">已添加并保存 responses_listen（端口可在上方 JSON 改），监听口已随保存启动，现在就能用下面的命令</span>';
};
// 拼两行终端命令；qs 里的 base 已 encodeURIComponent，ctx/compact/action 为数字或固定字面量
function codexScriptCmds(qs){
  const o = location.origin;
  return {
    win: "irm '" + o + "/__codexsetup.ps1?" + qs + "' | iex",
    sh: "bash <(curl -fsSL '" + o + "/__codexsetup.sh?" + qs + "')"
  };
}
function genCodexCmds(){
  const ta = document.getElementById('cfg');
  if(!ta.value.trim()) return; // 配置尚未加载
  // 还原不碰代理：即使 responses_listen 缺失也直接给命令（也就无需「添加该功能」提示）
  if(document.getElementById('codexAction').value === '__restore__'){
    document.getElementById('codexMsg').textContent = '';
    setCodexUiEnabled(true);
    const cmds = codexScriptCmds('action=restore');
    document.getElementById('codexCmdWin').textContent = cmds.win;
    document.getElementById('codexCmdSh').textContent = cmds.sh;
    return;
  }
  let c;
  try{ c = JSON.parse(ta.value); }
  catch(e){
    // 打字途中解析失败：不动现有内容，只提示
    document.getElementById('codexMsg').innerHTML = '<span class="err">配置 JSON 暂无法解析，命令保持上次有效内容</span>';
    return;
  }
  const addr = String(c.responses_listen || '').trim();
  if(!addr || /['"\s]/.test(addr)){ document.getElementById('codexMsg').textContent = ''; setCodexUiEnabled(false); return; }
  document.getElementById('codexMsg').textContent = '';
  setCodexUiEnabled(true);
  // 保留名检查：pattern 全字撞 "Fallback"/"fast_route" 的路由不生效（服务端路由时直接跳过），点名提醒改名
  let reservedName = '';
  for(const r of (c.routes || [])){
    if(!r) continue;
    for(const p of (Array.isArray(r.pattern) ? r.pattern : [r.pattern])){
      if(p === 'Fallback' || p === 'fast_route'){ reservedName = p; break; }
    }
    if(reservedName) break;
  }
  if(reservedName){
    document.getElementById('codexMsg').innerHTML = '<span class="err">⚠ pattern 不允许全字叫 "' + reservedName + '"（* 兜底路由与 fast 通道的保留名），撞名的路由不生效，请改名</span>';
  }
  const cmds = codexScriptCmds('base=' + encodeURIComponent('http://' + addr + '/v1') + windowQueryParts());
  document.getElementById('codexCmdWin').textContent = cmds.win;
  document.getElementById('codexCmdSh').textContent = cmds.sh;
}
document.getElementById('cfg').addEventListener('input', genCodexCmds);
document.getElementById('codexAction').onchange = genCodexCmds;
function codexCopyCmd(id, hint){
  return async () => {
    try{
      await navigator.clipboard.writeText(document.getElementById(id).textContent);
      document.getElementById('codexMsg').innerHTML = '<span class="ok">已复制，' + hint + '</span>';
    }catch(e){ document.getElementById('codexMsg').innerHTML = '<span class="err">复制失败: '+e+'（可手动选中命令复制）</span>'; }
  };
}
document.getElementById('codexCopyWin').onclick = codexCopyCmd('codexCmdWin', '粘贴到 PowerShell 窗口回车即运行');
document.getElementById('codexCopySh').onclick = codexCopyCmd('codexCmdSh', '粘贴到终端回车即运行');

// ---- Grok 一键配置：地址取自 responses_listen；命令由 /__groksetup.ps1|sh 按参数烤制 ----
// 脚本只写地址、开关与窗口设置（不写默认模型）：模型名由 Grok 内置目录提供，代理按 routes 的 pattern 路由原生名
function setGrokUiEnabled(on){
  document.getElementById('grokEnable').style.display = on ? 'none' : '';
  document.getElementById('grokGen').classList.toggle('off', !on);
  if(!on){
    document.getElementById('grokCmdWin').textContent = '（Responses API 未启用：点上方「是，添加并保存」后这里才会生成命令）';
    document.getElementById('grokCmdSh').textContent = '（同上）';
  }
}
// 「是，添加并保存」：与 Codex 面板同一操作（responses_listen 一行插入后走既有保存流程）
document.getElementById('grokEnableBtn').onclick = () => {
  const ta = document.getElementById('cfg');
  const lines = ta.value.split('\n');
  let idx = lines.findIndex(l => /^\s*"listen"\s*:/.test(l));
  if(idx < 0) idx = lines.findIndex(l => l.indexOf('{') >= 0);
  if(idx < 0){ document.getElementById('grokEnableMsg').innerHTML = '<span class="err">找不到插入位置，请手动在配置 JSON 里加一行 "responses_listen": "127.0.0.1:8081",</span>'; return; }
  const indent = (lines[idx].match(/^\s*/) || [''])[0];
  lines.splice(idx + 1, 0, indent + '"responses_listen": "127.0.0.1:8081",');
  ta.value = lines.join('\n');
  document.getElementById('grokEnableMsg').textContent = '';
  document.getElementById('saveBtn').click();
  genGrokCmds();
  document.getElementById('grokMsg').innerHTML = '<span class="ok">已添加并保存 responses_listen（端口可在上方 JSON 改），监听口已随保存启动，现在就能用下面的命令</span>';
};
function grokScriptCmds(qs){
  const o = location.origin;
  return {
    win: "irm '" + o + "/__groksetup.ps1?" + qs + "' | iex",
    sh: "bash <(curl -fsSL '" + o + "/__groksetup.sh?" + qs + "')"
  };
}
function genGrokCmds(){
  const ta = document.getElementById('cfg');
  if(!ta.value.trim()) return; // 配置尚未加载
  // 还原不碰代理：即使 responses_listen 缺失也直接给命令
  if(document.getElementById('grokAction').value === '__restore__'){
    document.getElementById('grokMsg').textContent = '';
    setGrokUiEnabled(true);
    const cmds = grokScriptCmds('action=restore');
    document.getElementById('grokCmdWin').textContent = cmds.win;
    document.getElementById('grokCmdSh').textContent = cmds.sh;
    return;
  }
  let c;
  try{ c = JSON.parse(ta.value); }
  catch(e){
    document.getElementById('grokMsg').innerHTML = '<span class="err">配置 JSON 暂无法解析，命令保持上次有效内容</span>';
    return;
  }
  const addr = String(c.responses_listen || '').trim();
  if(!addr || /['"\s]/.test(addr)){ document.getElementById('grokMsg').textContent = ''; setGrokUiEnabled(false); return; }
  document.getElementById('grokMsg').textContent = '';
  setGrokUiEnabled(true);
  let qs = 'base=' + encodeURIComponent('http://' + addr + '/v1') + windowQueryParts();
  // 三态：勾选=1（写入 retained），未勾选=0（删掉脚本写过的 retained，空表一并去掉）；
  // 不带这个参数是旧链接的语义（不碰该表），所以每次都显式发一个值。
  qs += '&cache=' + (document.getElementById('grokCache').checked ? '1' : '0');
  const cmds = grokScriptCmds(qs);
  document.getElementById('grokCmdWin').textContent = cmds.win;
  document.getElementById('grokCmdSh').textContent = cmds.sh;
}
document.getElementById('cfg').addEventListener('input', genGrokCmds);
document.getElementById('grokAction').onchange = genGrokCmds;
document.getElementById('grokCache').addEventListener('change', genGrokCmds);
function grokCopyCmd(id, hint){
  return async () => {
    try{
      await navigator.clipboard.writeText(document.getElementById(id).textContent);
      document.getElementById('grokMsg').innerHTML = '<span class="ok">已复制，' + hint + '</span>';
    }catch(e){ document.getElementById('grokMsg').innerHTML = '<span class="err">复制失败: '+e+'（可手动选中命令复制）</span>'; }
  };
}
document.getElementById('grokCopyWin').onclick = grokCopyCmd('grokCmdWin', '粘贴到 PowerShell 窗口回车即运行');
document.getElementById('grokCopySh').onclick = grokCopyCmd('grokCmdSh', '粘贴到终端回车即运行');

// ---- Claude Code 一键配置：写环境变量（ANTHROPIC_BASE_URL 取 listen 地址），不写配置文件 ----
// 不写任何模型名：Claude Code 使用自己内置的模型名；ANTHROPIC_MODEL 已设置时脚本只警告、原样保留
function claudeScriptCmds(qs){
  const o = location.origin;
  return {
    win: "irm '" + o + "/__claudesetup.ps1?" + qs + "' | iex",
    sh: "bash <(curl -fsSL '" + o + "/__claudesetup.sh?" + qs + "')"
  };
}
function genClaudeCmds(){
  const ta = document.getElementById('cfg');
  if(!ta.value.trim()) return; // 配置尚未加载
  // 还原不碰代理：即使 listen 缺失也直接给命令
  if(document.getElementById('claudeAction').value === '__restore__'){
    document.getElementById('claudeMsg').textContent = '';
    const cmds = claudeScriptCmds('action=restore');
    document.getElementById('claudeCmdWin').textContent = cmds.win;
    document.getElementById('claudeCmdSh').textContent = cmds.sh;
    return;
  }
  let c;
  try{ c = JSON.parse(ta.value); }
  catch(e){
    document.getElementById('claudeMsg').innerHTML = '<span class="err">配置 JSON 暂无法解析，命令保持上次有效内容</span>';
    return;
  }
  const addr = String(c.listen || '').trim();
  if(!addr || /['"\s]/.test(addr)){
    document.getElementById('claudeMsg').innerHTML = '<span class="err">配置的 listen 无效，无法生成命令（改好 listen 或选「还原配置」）</span>';
    document.getElementById('claudeCmdWin').textContent = '';
    document.getElementById('claudeCmdSh').textContent = '';
    return;
  }
  document.getElementById('claudeMsg').textContent = '';
  const cmds = claudeScriptCmds('base=' + encodeURIComponent('http://' + addr) + windowQueryParts());
  document.getElementById('claudeCmdWin').textContent = cmds.win;
  document.getElementById('claudeCmdSh').textContent = cmds.sh;
}
document.getElementById('cfg').addEventListener('input', genClaudeCmds);
document.getElementById('claudeAction').onchange = genClaudeCmds;
function claudeCopyCmd(id, hint){
  return async () => {
    try{
      await navigator.clipboard.writeText(document.getElementById(id).textContent);
      document.getElementById('claudeMsg').innerHTML = '<span class="ok">已复制，' + hint + '</span>';
    }catch(e){ document.getElementById('claudeMsg').innerHTML = '<span class="err">复制失败: '+e+'（可手动选中命令复制）</span>'; }
  };
}
document.getElementById('claudeCopyWin').onclick = claudeCopyCmd('claudeCmdWin', '粘贴到 PowerShell 窗口回车即运行');
document.getElementById('claudeCopySh').onclick = claudeCopyCmd('claudeCmdSh', '粘贴到终端回车即运行');

// ---- 一键配置客户端下拉：选中哪个就只显示哪个面板 ----
function showSetupClient(v){
  document.getElementById('codexBox').style.display = (v === 'codex') ? '' : 'none';
  document.getElementById('grokBox').style.display = (v === 'grok') ? '' : 'none';
  document.getElementById('claudeBox').style.display = (v === 'claude') ? '' : 'none';
  if(v === 'grok') genGrokCmds();
  else if(v === 'claude') genClaudeCmds();
  else genCodexCmds();
}
document.getElementById('setupClient').onchange = () => {
  const v = document.getElementById('setupClient').value;
  syncWindowDefaultsForTool(v);
  showSetupClient(v);
};

// ---- 配置文件切换 ----
document.getElementById('cfgSelect').onchange = async () => {
  const name = document.getElementById('cfgSelect').value;
  const sw = document.getElementById('cfgSwitchMsg');
  sw.innerHTML = '切换中…';
  try{
    const r = await fetch('/__switch',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({name})});
    if(r.ok){
      const d = await r.json();
      sw.innerHTML = '<span class="ok">已切换到 '+d.current+'</span>';
      loadConfig();
    } else {
      sw.innerHTML = '<span class="err">失败: '+await r.text()+'</span>';
      loadConfig();
    }
  }catch(e){
    sw.innerHTML = '<span class="err">失败: '+e+'</span>';
  }
};
document.getElementById('cfgRefreshBtn').onclick = async () => {
  try{
    const r = await fetch('/__configs',{cache:'no-store'});
    const d = await r.json();
    fillCfgLists(d);
    document.getElementById('cfgSwitchMsg').innerHTML = '<span class="ok">列表已刷新</span>';
  }catch(e){
    document.getElementById('cfgSwitchMsg').innerHTML = '<span class="err">刷新失败: '+e+'</span>';
  }
};

// ---- 配置文件 新建/重命名/删除 ----
function setSwitchMsg(cls, txt){ document.getElementById('cfgSwitchMsg').innerHTML = '<span class="'+cls+'">'+txt+'</span>'; }

document.getElementById('cfgNewBtn').onclick = async () => {
  const name = prompt('新建配置文件名（无需 .json 后缀）：');
  if(!name) return;
  setSwitchMsg('', '新建中…');
  try{
    const r = await fetch('/__newconfig',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({name:name})});
    if(r.ok){ const d = await r.json(); setSwitchMsg('ok', '已新建并切换到 '+d.current); loadConfig(); }
    else { setSwitchMsg('err', '失败: '+await r.text()); }
  }catch(e){ setSwitchMsg('err', '失败: '+e); }
};

document.getElementById('cfgRenameBtn').onclick = async () => {
  const sel = document.getElementById('cfgSelect');
  // 旧名用 prompt 输入（默认下拉值，可改），跟下拉选中解耦——理由同删除。
  const old = prompt('重命名哪个配置（输入文件名）：', sel.value);
  if(!old) return;
  const newName = prompt('将「'+old+'」重命名为（无需 .json 后缀）：');
  if(!newName) return;
  setSwitchMsg('', '重命名中…');
  try{
    const r = await fetch('/__renameconfig',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({old:old,new:newName})});
    if(r.ok){ const d = await r.json(); setSwitchMsg('ok', '已重命名，当前 '+d.current); loadConfig(); }
    else { setSwitchMsg('err', '失败: '+await r.text()); }
  }catch(e){ setSwitchMsg('err', '失败: '+e); }
};

// 删除配置：点「删除」弹出窗口选要删的（排除当前生效的，当前删不掉），
// 与切换下拉 cfgSelect 解耦：下拉切换会即时生效，不能把删除目标绑在它上面。
const delModal = document.getElementById('cfgDelModal');
const delSel = document.getElementById('cfgDelSelect');
const delMsg = document.getElementById('cfgDelMsg');
function delModalShow(){ delModal.style.display = 'flex'; }
function delModalHide(){ delModal.style.display = 'none'; }

document.getElementById('cfgDelBtn').onclick = async () => {
  try{
    const r = await fetch('/__configs',{cache:'no-store'});
    const d = await r.json();
    const deletable = (d.files||[]).filter(f => f !== d.current);
    delSel.innerHTML = deletable.map(f => '<option value="'+f+'">'+f+'</option>').join('');
    delSel.disabled = deletable.length === 0;
    delMsg.textContent = deletable.length === 0 ? '当前目录下没有可删除的配置' : '';
    delModalShow();
  }catch(e){ setSwitchMsg('err', '加载配置列表失败: '+e); }
};
delModal.onclick = (ev) => { if(ev.target === delModal) delModalHide(); }; // 点遮罩关闭
document.getElementById('cfgDelCancelBtn').onclick = delModalHide;
document.getElementById('cfgDelConfirmBtn').onclick = async () => {
  const name = delSel.value;
  if(!name){ delMsg.textContent = '请先选择要删除的配置'; return; }
  if(!confirm('确定删除「'+name+'」？此操作不可恢复。')) return;
  if(!confirm('再次确认：真的要删除「'+name+'」吗？')) return;
  delMsg.textContent = '删除中…';
  try{
    const r = await fetch('/__delconfig',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({name:name})});
    if(r.ok){ delModalHide(); setSwitchMsg('ok', '已删除 '+name); loadConfig(); }
    else { delMsg.textContent = '失败: '+await r.text(); }
  }catch(e){ delMsg.textContent = '失败: '+e; }
};

// ---- 清空统计（切换配置不再自动清，独立按钮）----
document.getElementById('resetStatsBtn').onclick = async () => {
  if(!confirm('确定清空所有累计统计？（含最近完成的流列表；在途流与流编号不清）')) return;
  try{
    const r = await fetch('/__resetstats',{method:'POST'});
    if(!r.ok) alert('失败: '+await r.text());
  }catch(e){ alert('失败: '+e); }
};

// ---- 设置保留完成流个数 N ----
// 轮询每 0.5s 用服务端值回填输入框（输入框无焦点时）。点「设置」会先触发 mousedown 把焦点
// 移出输入框，若轮询恰好插在 mousedown 与 click 之间，输入框被刷回旧值、click 读到旧值——
// 所以 mousedown 时先把值存下，click 用存下的值，杜绝这个竞态。
var fcCapPending = null;
document.getElementById('finishedCapBtn').onmousedown = function(){
  fcCapPending = document.getElementById('finishedCapInput').value;
};
document.getElementById('finishedCapBtn').onclick = async () => {
  var n = parseInt(fcCapPending !== null ? fcCapPending : document.getElementById('finishedCapInput').value, 10);
  fcCapPending = null;
  if(isNaN(n) || n < 0) n = 0;
  if(n > 200) n = 200;
  document.getElementById('finishedCapInput').value = n;
  var msg = document.getElementById('finishedCapMsg');
  msg.innerHTML = '<span style="color:#9a9a9a">设置中…</span>';
  try{
    const r = await fetch('/__finishedcap',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({n:n})});
    if(r.ok){ const d = await r.json(); msg.innerHTML = '<span class="ok">已设为 '+d.n+'</span>'; }
    else { msg.innerHTML = '<span class="err">失败: '+await r.text()+'</span>'; }
  }catch(e){ msg.innerHTML = '<span class="err">失败: '+e+'</span>'; }
};

// ---- 清空日志（仅内存缓冲，不影响 log_file）----
document.getElementById('clearLogsBtn').onclick = async () => {
  try{
    const r = await fetch('/__clearlogs',{method:'POST'});
    if(!r.ok) alert('失败: '+await r.text());
  }catch(e){ alert('失败: '+e); }
};

// ---- 关闭流内容查看：回到「自动跟踪预览」或空闲占位（查看区始终占位，高度不变）----
document.getElementById('flightViewClose').onclick = () => {
  // 关闭手选单流：清 selectedFlight 回到自动跟踪/占位状态，但不动 autoTrack 勾选
  selectedFlight = 0;
  flightEnded = false;
  lastRaw = '';
  flightViewWhat = 'resp';
  lastReqRaw = '';
  flightViewSide = 'up';
  flightViewTree = false;
  flightViewTreeManual = false;
  var fv = document.getElementById('flightView');
  fv.classList.remove('gridMode');
  fv.innerHTML = '';
  fv.style.gridTemplateColumns = '';
  updateFlightViewChrome();
  // 下一次轮询会把内容换成预览网格或占位提示；这里先给占位，避免短暂空着
  viewerIdle('输出查看', '点击上方任意一行查看该流的内容。');
};
// 自动跟踪最新流开关：勾选时清手选单流，回 grid；取消勾选则隐藏
document.getElementById('autoTrackChk').onchange = function(){
  autoTrack = this.checked;
  if(autoTrack){
    selectedFlight = 0;
    flightEnded = false;
    lastRaw = '';
    flightViewWhat = 'resp';
    lastReqRaw = '';
    flightViewSide = 'up';
    flightViewTree = false;
    flightViewTreeManual = false;
  }
  updateFlightViewChrome();
};
// 最多并排显示多少个在途流（1..20）
document.getElementById('maxFlightsInput').onchange = function(){
  var n = parseInt(this.value, 10);
  if(isNaN(n) || n < 1) n = 1;
  if(n > 20) n = 20;
  this.value = n;
  maxFlights = n;
  fitStatusLayout(); // 窗口尺寸未变，这里只是保持一致（布局不再依赖「预览最多」）
};
document.getElementById('flightViewRawBtn').onclick = () => {
  flightViewRaw = !flightViewRaw;
  document.getElementById('flightViewRawBtn').textContent = flightViewRaw ? '显示解析' : '显示原始';
  var fv = document.getElementById('flightView');
  if(selectedFlight) return; // 单流视图里本按钮隐藏：渲染/流式原始 由「看…」按钮循环切换
  if(autoTrack){
    // 多流模式：用缓存的 autoRaws 重渲染每个 cell
    Array.from(fv.children).forEach(function(cell){
      var raw = autoRaws[cell.dataset.id];
      var pre = cell.querySelector('.cellPre');
      if(pre && raw !== undefined){
        if(flightViewRaw){ pre.textContent = raw; } else { var h = parseSSEHTML(raw); pre.innerHTML = h || '<span class="ss-empty">（未解析出内容，点「显示原始」查看）</span>'; }
      }
    });
  }
};
// ---- 查看内容四态切换（请求体 → 输出[渲染] → 输出[流式原始] → 输出[非流式] 循环；仅手选单流；请求体拉一次即静态，下载用同一缓存）----
document.getElementById('flightViewWhatBtn').onclick = async () => {
  if(!selectedFlight) return;
  var keepTree = flightViewTree; // 树开着则跟随内容重成树：新内容能成树就不退出交互
  if(flightViewWhat === 'asm'){
    // 输出[非流式] → 请求体：拉一次静态请求体
    flightViewWhat = 'req';
    updateFlightViewChrome();
    await fetchFlightViewSide();
    updateFlightViewChrome();
  } else {
    // 请求体 → 输出[渲染] → 输出[流式原始] → 输出[非流式]：同一份 lastRaw 三种渲染，未结束的流下一次 poll 继续刷新
    flightViewWhat = flightViewWhat==='req' ? 'resp' : (flightViewWhat==='resp' ? 'raw' : 'asm');
    updateFlightViewChrome();
    renderRespFromLastRaw();
  }
  // 树跟随/默认成树只覆盖 JSON 格式状态（见 jsonViewState）；切入 渲染/流式原始 文本视图时正常退出树
  if(jsonViewState()){
    if(keepTree || !flightViewTreeManual) await autoFlightTree();
  } else if(keepTree){ flightViewTree = false; updateFlightViewChrome(); }
};
// fetchFlightViewSide 按当前 请求体/输出 + 链路侧 拉一次查看区内容（看请求体/切链路侧共用）；
// 服务端缺侧回退时经 X-Proxy429-Side 头告知实际侧，回退提示显示在链路按钮旁。
async function fetchFlightViewSide(){
  if(!selectedFlight) return;
  var fv = document.getElementById('flightView');
  var note = document.getElementById('flightViewSideNote');
  if(flightViewWhat==='req'){
    fv.textContent = '加载中…';
    try{
      const r = await fetch('/__flightreq?id='+selectedFlight+'&side='+flightViewSide,{cache:'no-store'});
      if(r.ok){
        note.textContent = (r.headers.get('X-Proxy429-Side')||'up') !== flightViewSide ? '（该侧无记录，显示另一侧）' : '';
        lastReqRaw = await r.text();
        renderReqBody();
      } else {
        lastReqRaw = '';
        note.textContent = '';
        fv.textContent = '（'+await r.text()+'）'; // 404: stream does not exist or no request body recorded
      }
    }catch(e){ fv.textContent = '（请求体拉取失败）'; }
  } else {
    try{
      const r = await fetch('/__flight?id='+selectedFlight+'&side='+flightViewSide,{cache:'no-store'});
      if(r.ok){
        note.textContent = (r.headers.get('X-Proxy429-Side')||'up') !== flightViewSide ? '（该侧无记录，显示另一侧）' : '';
        lastRaw = await r.text();
        renderRespFromLastRaw();
      }
    }catch(e){}
  }
}
// 链路侧切换：上游侧=代理↔上游（请求体是实发上游的、输出是上游回来的原始流），
// 下游侧=下游↔代理（客户端发出/实际收到的）。输出视图立拉一次覆盖 lastRaw，
// 在途流随后由 poll 按新侧续刷；请求体视图立拉静态内容。
document.getElementById('flightViewSideBtn').onclick = async () => {
  if(!selectedFlight) return;
  flightViewSide = flightViewSide==='up' ? 'down' : 'up';
  document.getElementById('flightViewSideNote').textContent = '';
  updateFlightViewChrome();
  await fetchFlightViewSide();
  // 树开着则跟随切侧重成树；树没开但当前是 JSON 格式状态且未被手动钉住时默认成树；不能成树由 autoFlightTree 退回常规渲染并关状态
  if(flightViewTree || (!flightViewTreeManual && jsonViewState())) await autoFlightTree();
};
// ---- 交互式 JSON 树查看（按钮恒可用；第一层默认展开，更深层点键懒展开）----
// 数据源：请求体视图用已拉取的 lastReqRaw；输出视图该侧有完整副本时优先拉 full=1 完整版，
// 取不到（缺侧/无副本/拉取失败）就对手头浏览内容 lastRaw（前 256KB，截断尾事件按原文挂入）成树——
// 能显示在屏上的内容就能交互看。切链路侧/切「看…」状态时由 autoFlightTree 重调本函数，树跟随内容。
// 返回 true=已成树；false=内容不可成树（已把提示文案写进查看区，调用方据此退回常规渲染）。
async function renderFlightTree(){
  var fv = document.getElementById('flightView');
  var fl = flightFlags[selectedFlight] || {};
  var text = '', err = '';
  if(flightViewWhat==='req'){
    text = lastReqRaw;
    if((flightViewSide==='down' ? fl.rdt : fl.rt) === true) err = '（该流请求体只剩截断版（前 256KB），不是完整 JSON，无法交互查看）';
    else if(!text) err = '（该流未记录请求体，可点「看输出[渲染]」再点回重试）';
  } else {
    if((flightViewSide==='down' ? fl.hfd : fl.hf) === true){
      fv.textContent = '加载中…';
      try{
        const r = await fetch('/__flight?id='+selectedFlight+'&full=1&side='+flightViewSide,{cache:'no-store'});
        if(r.ok) text = await r.text();
      }catch(e){}
    }
    if(!text) text = lastRaw; // 无完整副本可用时退回手头浏览内容（截断版也能成树，覆盖已到部分）
    if(!text) err = '（该流暂无输出内容可交互查看）';
  }
  if(err){ fv.textContent = err; return false; }
  // 先按整个 JSON 解析；失败按状态分流：非流式视图把 SSE 事件流组装成最终对象（便于按结构看树），其余按事件数组解析。
  // 完整副本整理不出（如副本缺头）时退回手头浏览内容再试一次——能显示在屏上的内容就能交互看。
  var tryTreeVal = function(t){
    if(!t) return null;
    try{ return JSON.parse(t); }catch(e){}
    if(flightViewWhat==='asm'){
      var ar = assembleSSEToObject(t);
      return ar ? ar.obj : null;
    }
    var arr = sseToJSONArray(t);
    return arr.length ? arr : null;
  };
  var val = tryTreeVal(text);
  if(val === null && flightViewWhat !== 'req' && text !== lastRaw) val = tryTreeVal(lastRaw);
  if(val === null){ fv.textContent = '（内容不是 JSON 也不是 SSE 事件流，无法交互查看）'; return false; }
  fv.innerHTML = '';
  fv.appendChild(jsonTreeRoot(val));
  return true;
}
// jsonViewState 判定当前查看状态的内容是否天然是 JSON：请求体（恒为 JSON 文本）；输出[非流式]（事件流组装出的最终
// JSON，仅流结束后默认成树——在途时保持实况文本）。输出[渲染]=可读文本、[流式原始]=逐字原文，是文本视图，不算 JSON 格式。
function jsonViewState(){ return flightViewWhat==='req' || (flightViewWhat==='asm' && flightEnded); }
// autoFlightTree 自动/跟随成树：内容能成树就交互看（树状态开），不能成树则退回当前 请求体/输出 的常规渲染并关掉树状态。
// 用于两处：「看…」四态切换、链路侧切换；手动点过「退出交互」的选择由 flightViewTreeManual 钉住，不走本函数。
async function autoFlightTree(){
  if(await renderFlightTree()){ flightViewTree = true; }
  else { flightViewTree = false; if(flightViewWhat==='req'){ renderReqBody(); } else renderRespFromLastRaw(); }
  updateFlightViewChrome();
}
document.getElementById('flightViewTreeBtn').onclick = async () => {
  if(!selectedFlight) return;
  flightViewTreeManual = true; // 手动钉住：本次选择内自动成树不再介入（重选流复位）
  if(flightViewTree){
    // 退出交互：回到当前 请求体/输出 的常规渲染
    flightViewTree = false;
    updateFlightViewChrome();
    if(flightViewWhat==='req'){ if(lastReqRaw) renderReqBody(); } else renderRespFromLastRaw();
    return;
  }
  flightViewTree = true;
  updateFlightViewChrome();
  await renderFlightTree();
};
// ---- 下载（服务端下发 fullStore 为真时按钮可见，恒真）：点击才拉取完整内容，Blob 落盘 ----
// saveBlobText 落盘文本：能解析成 JSON 则美化（pretty，2 空格缩进）存 .json，否则逐字原文存 .txt。
function saveBlobText(text, base){
  var ext = '.txt';
  try{
    text = JSON.stringify(JSON.parse(text), null, 2);
    ext = '.json';
  }catch(e){}
  var a = document.createElement('a');
  a.href = URL.createObjectURL(new Blob([text], {type:'application/octet-stream'}));
  a.download = base+ext;
  a.click();
  setTimeout(function(){ URL.revokeObjectURL(a.href); }, 1000);
}
document.getElementById('flightViewDlBtn').onclick = async () => {
  if(!selectedFlight) return;
  try{
    const r = await fetch('/__flightreq?id='+selectedFlight+'&side='+flightViewSide,{cache:'no-store'});
    if(!r.ok){ alert('下载失败: '+await r.text()); return; }
    // 文件名带实际返回侧（缺侧回退时按服务端告知的侧命名，不误导）
    saveBlobText(await r.text(), 'flight-'+selectedFlight+'-request-'+(r.headers.get('X-Proxy429-Side')||flightViewSide));
  }catch(e){ alert('下载失败: '+e); }
};
document.getElementById('flightViewDlOutBtn').onclick = async () => {
  if(!selectedFlight) return;
  try{
    const r = await fetch('/__flight?id='+selectedFlight+'&full=1&side='+flightViewSide,{cache:'no-store'});
    if(!r.ok){ alert('下载失败: '+await r.text()); return; }
    saveBlobText(await r.text(), 'flight-'+selectedFlight+'-output-'+(r.headers.get('X-Proxy429-Side')||flightViewSide));
  }catch(e){ alert('下载失败: '+e); }
};

// ---- 缓存命中明细：hover tooltip + 点击放大弹窗 ----
var latestModelStats = [];
var latestCacheObs = [];
var latestHeat = [];
var latestHeatBase = 0;
var heatMetric = 2; // 活跃度着色口径：0=请求次数 1=输入+输出 2=输出（默认）
var latestClsHits = 0;    // 分类器命中总量（classifiers：无论是否分流/改写都计）
var latestClsNoThink = 0; // 其中实际改写思考配置的次数（classifierNoThink：off 或 low）
var latestClsHitsCC = 0, latestClsHitsCodex = 0, latestClsHitsGrok = 0; // 分源命中：Claude Code / Codex / Grok Build
var latestClsRwCC = 0, latestClsRwCodex = 0, latestClsRwGrok = 0; // 分源思考改写（关思考或降 low）
function cacheHitPct(cr, input, cc){ const d=input+cr+(cc||0); return d>0 ? (cr*100/d).toFixed(1)+'%' : '-'; }
// cacheTableHTML 生成按模型的缓存命中明细表格（全局卡片与流系列弹窗共用）；big=true 用大字号（弹窗用）
function cacheTableHTML(rows, big){
  if(!rows.length) return '<div style="color:#888">暂无数据</div>';
  var fs = big ? '14px' : '12px';
  var h = '<table style="border-collapse:collapse;width:100%;font-size:'+fs+'"><thead><tr style="color:#9a9a9a;text-align:left">'+
    '<th style="padding:3px 12px 3px 0">模型</th><th style="padding:3px 12px 3px 0;text-align:right">命中率</th>'+
    '<th style="padding:3px 12px 3px 0;text-align:right">命中token</th><th style="padding:3px 12px 3px 0;text-align:right">写入token</th>'+
    '<th style="padding:3px 12px 3px 0;text-align:right">未命中token</th><th style="padding:3px 0;text-align:right">输出token</th></tr></thead><tbody>';
  rows.forEach(function(m){
    h += '<tr style="color:#d4d4d4"><td style="padding:3px 12px 3px 0">'+esc(m.model)+'</td>'+
      '<td style="padding:3px 12px 3px 0;text-align:right">'+cacheHitPct(m.cacheRead, m.input, m.cacheCreation)+'</td>'+
      '<td style="padding:3px 12px 3px 0;text-align:right">'+fmtNum(m.cacheRead)+'</td>'+
      '<td style="padding:3px 12px 3px 0;text-align:right">'+fmtNum(m.cacheCreation||0)+'</td>'+
      '<td style="padding:3px 12px 3px 0;text-align:right">'+fmtNum(m.input)+'</td>'+
      '<td style="padding:3px 0;text-align:right">'+fmtNum(m.output)+'</td></tr>';
  });
  return h + '</tbody></table>';
}
function cacheRowsHTML(big){ return cacheTableHTML(latestModelStats, big); }
function refreshCacheTip(){ document.getElementById('cacheTip').innerHTML = '<div style="color:#9a9a9a;margin-bottom:4px">缓存命中明细（按上游模型）</div>' + cacheRowsHTML(false); }
// 流系列缓存命中弹窗：点击「流」表的流编号打开；服务端 /__lineage?id=N 沿前置链（last）把整条系列按真实上游
// 模型汇总。服务端另有独立于「保留完成流」的轻量归档（ArchivedLineage，4096 条），系列几百个也能完整求和；
// 万一归档也滚过去了，响应带 partial/missing 注明缺失的前置未计入。长链标题压缩成首尾各三个编号加总数。
var cacheModalMode = 'all'; // 'all' = 点击缓存命中卡片（全局）；'lineage' = 点击流编号（该流及其所有前置流）
var cacheModalLineageId = 0;
var cacheModalLineageCache = null; // 最近一次成功的 /__lineage 结果（id 相同才复用）
var cacheModalLineageReq = 0; // 请求序号：晚到的旧响应丢弃
var cacheModalLineageError = '';
var cacheModalTitleAll = document.getElementById('cacheModalTitle').textContent;
function lineageTitle(ids){
  if(ids.length <= 8) return ids.map(function(i){ return '#'+i; }).join(' → ');
  var head = ids.slice(0,3).map(function(i){ return '#'+i; }).join(' → ');
  var tail = ids.slice(-3).map(function(i){ return '#'+i; }).join(' → ');
  return head + ' → … → ' + tail + '（共 ' + ids.length + ' 个流）';
}
function fetchLineage(id){
  var req = ++cacheModalLineageReq;
  cacheModalLineageError = '';
  fetch('/__lineage?id='+id,{cache:'no-store'}).then(function(r){
    if(!r.ok) throw new Error('HTTP '+r.status);
    return r.json();
  }).then(function(res){
    if(req !== cacheModalLineageReq || cacheModalMode !== 'lineage' || cacheModalLineageId !== id) return;
    if(cacheModalLineageCache && cacheModalLineageCache.id === id && JSON.stringify(cacheModalLineageCache) === JSON.stringify(res)) return;
    cacheModalLineageCache = res;
    refreshCacheModal();
  }).catch(function(e){
    if(req !== cacheModalLineageReq || cacheModalMode !== 'lineage' || cacheModalLineageId !== id) return;
    cacheModalLineageError = String((e && e.message) || e);
    refreshCacheModal();
  });
}
function showLineageModal(id){
  cacheModalMode = 'lineage';
  cacheModalLineageId = id;
  cacheModalLineageCache = null;
  cacheModalLineageError = '';
  refreshCacheModal();
  document.getElementById('cacheModal').style.display = 'flex';
  fetchLineage(id);
}
function refreshCacheModal(){
  var titleEl = document.getElementById('cacheModalTitle');
  if(cacheModalMode === 'lineage'){
    var res = cacheModalLineageCache;
    if(!res || res.id !== cacheModalLineageId){
      titleEl.textContent = cacheModalTitleAll;
      document.getElementById('cacheModalTotal').textContent = '';
      document.getElementById('cacheModalBody').innerHTML = cacheModalLineageError ? '<div style="color:#888">加载失败: '+esc(cacheModalLineageError)+'</div>' : '<div style="color:#888">加载中…</div>';
      return;
    }
    if(!res.ids || !res.ids.length){
      titleEl.textContent = cacheModalTitleAll;
      document.getElementById('cacheModalTotal').textContent = '';
      document.getElementById('cacheModalBody').innerHTML = '<div style="color:#888">该流已不在保留列表中</div>';
      return;
    }
    var stats = res.models || [];
    titleEl.textContent = '缓存命中明细 · 流系列 ' + lineageTitle(res.ids);
    var tCr=0, tIn=0, tCc=0;
    stats.forEach(function(m){ tCr+=m.cacheRead; tIn+=m.input; tCc+=(m.cacheCreation||0); });
    document.getElementById('cacheModalTotal').textContent = '总计 '+cacheHitPct(tCr, tIn, tCc);
    var note = res.partial ? '<div style="color:#888;margin-top:10px">更早的 #'+res.missing+' 已不在保留列表中，未计入</div>' : '';
    document.getElementById('cacheModalBody').innerHTML = cacheTableHTML(stats, true) + note;
    return;
  }
  var tCr=0, tIn=0, tCc=0;
  latestModelStats.forEach(function(m){ tCr+=m.cacheRead; tIn+=m.input; tCc+=(m.cacheCreation||0); });
  titleEl.textContent = cacheModalTitleAll;
  document.getElementById('cacheModalTotal').textContent = '总计 '+cacheHitPct(tCr, tIn, tCc);
  document.getElementById('cacheModalBody').innerHTML = cacheRowsHTML(true) + cacheObsHTML();
}
// 活跃度热图着色口径切换：0=请求次数 1=输入+输出 2=输出。
function heatSetMetric(m){
  heatMetric = m;
  for(var k=0;k<3;k++) document.getElementById('heatM'+k).style.borderColor = (k===m?'#39d353':'');
  document.getElementById('heatModalBody').innerHTML = heatHTML();
}
// 活跃度热图单元格取值：v = [请求数, 输出 token, 输入 token, 上行字节, 下行字节]。
function heatCellVal(v){
  if(heatMetric===1) return v[1]+v[2];
  if(heatMetric===2) return v[1];
  return v[0];
}
// 活跃度热图：32 列 x 6 行滚动窗口，列 = 15 分钟一格，行 = 8 小时；右下 = 当前格，左上 = 48 小时前，
// 每 15 分钟最旧一格被挤出，不按日历日翻页。颜色按所选口径的值相对窗口内最大值分 4 级（GitHub 配色）。
function heatHTML(){
  if(!latestHeat.length) return '<div style="color:#888">暂无数据</div>';
  var lvlColor = ['#2d333b','#0e4429','#006d32','#26a641','#39d353'];
  var nowSlot = Math.floor(Date.now()/1000/900);
  var maxVal = 0, i, r, c;
  for(i=0;i<latestHeat.length;i++) if(latestHeat[i] && heatCellVal(latestHeat[i])>maxVal) maxVal = heatCellVal(latestHeat[i]);
  var firstSlot = nowSlot-191; // 滚动窗口最旧一格；末格（右下）= 当前槽 nowSlot
  var labels = ['-48h','-40h','-32h','-24h','-16h','-8h']; // 每行起点距现在的小时数，语言中立
  var h = '<div style="display:grid;grid-template-columns:auto repeat(32,12px);gap:2px;align-items:center;font-size:11px;color:#888">';
  h += '<div></div>';
  for(c=0;c<32;c++) h += '<div style="text-align:center;white-space:nowrap">'+(c%8===0?('+'+(c/4)+'h'):'')+'</div>';
  for(r=0;r<6;r++){
    h += '<div style="padding-right:4px;white-space:nowrap">'+labels[r]+'</div>';
    for(c=0;c<32;c++){
      var slot = firstSlot + r*32 + c;
      var idx = slot - latestHeatBase;
      var v = (idx>=0 && idx<latestHeat.length) ? latestHeat[idx] : null;
      var val = v ? heatCellVal(v) : 0;
      var lvl = val===0 ? 0 : Math.max(1, Math.ceil(val/maxVal*4));
      var tip = '';
      if(v && (v[0]||v[1]||v[2]||v[3]||v[4])){
        var st = new Date(slot*900*1000), en = new Date((slot+1)*900*1000);
        var p2 = function(x){ return (x<10?'0':'')+x; };
        tip = (st.getMonth()+1)+'-'+p2(st.getDate())+' '+p2(st.getHours())+':'+p2(st.getMinutes())+'–'+p2(en.getHours())+':'+p2(en.getMinutes())+' · '+v[0]+' 请求 · 输入 '+fmtNum(v[2])+' · 输出 '+fmtNum(v[1])+' · ↑'+fmtBytes(v[3])+' ↓'+fmtBytes(v[4]);
      }
      h += '<div'+(tip?(' title="'+tip+'"'):'')+' style="width:12px;height:12px;border-radius:2px;background:'+lvlColor[lvl]+'"></div>';
    }
  }
  h += '</div>';
  return h;
}
// 实测缓存时间表（按上游 URL+模型）：数据来自代理侧对同会话相邻流的实测，内存态
function cacheObsHTML(){
  if(!latestCacheObs.length) return '';
  var h = '<div style="color:#9a9a9a;margin:14px 0 4px">实测缓存时间（按上游 URL+模型）</div>'+
    '<table style="border-collapse:collapse;width:100%;font-size:14px"><thead><tr style="color:#9a9a9a;text-align:left">'+
    '<th style="padding:3px 12px 3px 0">模型</th><th style="padding:3px 12px 3px 0">URL</th>'+
    '<th style="padding:3px 12px 3px 0;text-align:right">缓存时间 ≥</th>'+
    '<th style="padding:3px 12px 3px 0;text-align:right">≥形成<span class="thq" title="下界数值形成至今的时长（m:ss 递增）。下界数值发生变化才重新起算；只新增支撑观测、数值不变时不重置；无下界观测时为 -">?</span></th>'+
    '<th style="padding:3px 12px 3px 0;text-align:right">缓存时间 &lt;</th>'+
    '<th style="padding:3px 12px 3px 0;text-align:right">&lt;形成<span class="thq" title="上界数值形成至今的时长（m:ss 递增）。上界数值发生变化（含被新存活观测否决定作废重测）才重新起算；只新增支撑观测、数值不变时不重置；无上界观测时为 -">?</span></th>'+
    '<th style="padding:3px 0;text-align:right">观测<span class="thq" title="支撑当前上下界的观测条数。上下界交叉时（新观测否定旧界——上游缓存时间中途变化或被提前驱逐），被否一侧作废重测，观测次数同步归零重计">?</span></th></tr></thead><tbody>';
  latestCacheObs.forEach(function(o){
    h += '<tr style="color:#d4d4d4"><td style="padding:3px 12px 3px 0">'+esc(o.model)+'</td>'+
      '<td style="padding:3px 12px 3px 0">'+esc(o.url)+'</td>'+
      '<td style="padding:3px 12px 3px 0;text-align:right">'+(o.alive||'-')+'</td>'+
      '<td style="padding:3px 12px 3px 0;text-align:right">'+(o.aliveAge||'-')+'</td>'+
      '<td style="padding:3px 12px 3px 0;text-align:right">'+(o.dead||'-')+'</td>'+
      '<td style="padding:3px 12px 3px 0;text-align:right">'+(o.deadAge||'-')+'</td>'+
      '<td style="padding:3px 0;text-align:right">'+o.samples+'</td></tr>';
  });
  return h + '</tbody></table>';
}
// 事件委托到卡片容器：hover 显示 tooltip，click 打开放大弹窗
cardsEl.addEventListener('mouseover', function(e){ if(e.target.closest('#cacheCard')){ refreshCacheTip(); document.getElementById('cacheTip').style.display='block'; } });
cardsEl.addEventListener('mouseout', function(e){ if(e.target.closest('#cacheCard')){ document.getElementById('cacheTip').style.display='none'; } });
cardsEl.addEventListener('click', function(e){ if(e.target.closest('#cacheCard')){ cacheModalMode = 'all'; refreshCacheModal(); document.getElementById('cacheModal').style.display='flex'; } });
// tooltip 跟随鼠标定位
document.addEventListener('mousemove', function(e){
  var tip = document.getElementById('cacheTip');
  if(tip.style.display !== 'none'){ tip.style.left = Math.min(e.clientX+12, window.innerWidth-560)+'px'; tip.style.top = (e.clientY+12)+'px'; }
  var rt = document.getElementById('retryTip');
  if(rt.style.display !== 'none'){ rt.style.left = Math.min(e.clientX+12, window.innerWidth-300)+'px'; rt.style.top = (e.clientY+12)+'px'; }
  var ct = document.getElementById('clsTip');
  if(ct.style.display !== 'none'){ ct.style.left = Math.min(e.clientX+12, window.innerWidth-560)+'px'; ct.style.top = (e.clientY+12)+'px'; }
});
// ---- 重试明细：hover tooltip + 点击放大弹窗（仿缓存命中）----
function retryRowsHTML(big){
  var rows = latestModelStats.filter(function(m){ return m.retries>0; });
  if(!rows.length) return '<div style="color:#888">暂无重试</div>';
  var fs = big ? '14px' : '12px';
  var h = '<table style="border-collapse:collapse;width:100%;font-size:'+fs+'"><thead><tr style="color:#9a9a9a;text-align:left">'+
    '<th style="padding:3px 12px 3px 0">模型</th><th style="padding:3px 0;text-align:right">重试次数</th></tr></thead><tbody>';
  rows.forEach(function(m){
    h += '<tr style="color:#d4d4d4"><td style="padding:3px 12px 3px 0">'+esc(m.model)+'</td><td style="padding:3px 0;text-align:right">'+m.retries+'</td></tr>';
  });
  return h + '</tbody></table>';
}
function refreshRetryTip(){ document.getElementById('retryTip').innerHTML = '<div style="color:#9a9a9a;margin-bottom:4px">重试明细（按路由目标模型）</div>' + retryRowsHTML(false); }
function refreshRetryModal(){
  var t=0;
  latestModelStats.forEach(function(m){ t+=m.retries; });
  document.getElementById('retryModalTotal').textContent = '总计 '+t;
  document.getElementById('retryModalBody').innerHTML = retryRowsHTML(true);
}
cardsEl.addEventListener('mouseover', function(e){ if(e.target.closest('#retryCard')){ refreshRetryTip(); document.getElementById('retryTip').style.display='block'; } });
cardsEl.addEventListener('mouseout', function(e){ if(e.target.closest('#retryCard')){ document.getElementById('retryTip').style.display='none'; } });
cardsEl.addEventListener('click', function(e){ if(e.target.closest('#retryCard')){ refreshRetryModal(); document.getElementById('retryModal').style.display='flex'; } });
// ---- 分类器明细：hover tooltip + 点击放大弹窗（仿重试）----
function clsRowsHTML(big){
  var fs = big ? '14px' : '12px';
  return '<table style="border-collapse:collapse;width:100%;font-size:'+fs+'">'+
    '<thead><tr style="color:#9a9a9a;text-align:left"><th style="padding:3px 12px 3px 0"></th><th style="padding:3px 12px 3px 0;text-align:right">Claude Code</th><th style="padding:3px 12px 3px 0;text-align:right">Codex</th><th style="padding:3px 12px 3px 0;text-align:right">Grok Build</th><th style="padding:3px 0;text-align:right">合计</th></tr></thead><tbody>'+
    '<tr style="color:#d4d4d4"><td style="padding:3px 12px 3px 0">命中</td><td style="padding:3px 12px 3px 0;text-align:right">'+latestClsHitsCC+'</td><td style="padding:3px 12px 3px 0;text-align:right">'+latestClsHitsCodex+'</td><td style="padding:3px 12px 3px 0;text-align:right">'+latestClsHitsGrok+'</td><td style="padding:3px 0;text-align:right">'+latestClsHits+'</td></tr>'+
    '<tr style="color:#d4d4d4"><td style="padding:3px 12px 3px 0">思考改写</td><td style="padding:3px 12px 3px 0;text-align:right">'+latestClsRwCC+'</td><td style="padding:3px 12px 3px 0;text-align:right">'+latestClsRwCodex+'</td><td style="padding:3px 12px 3px 0;text-align:right">'+latestClsRwGrok+'</td><td style="padding:3px 0;text-align:right">'+latestClsNoThink+'</td></tr>'+
    '</tbody></table>';
}
function refreshClsTip(){ document.getElementById('clsTip').innerHTML = '<div style="color:#9a9a9a;margin-bottom:4px">分类器明细（命中=无论是否分流/改写都计）</div>' + clsRowsHTML(false); }
function refreshClsModal(){
  document.getElementById('clsModalTotal').textContent = latestClsHits>0 ? '改写占比 '+Math.round(latestClsNoThink*100/latestClsHits)+'%' : '';
  document.getElementById('clsModalBody').innerHTML = clsRowsHTML(true);
}
cardsEl.addEventListener('mouseover', function(e){ if(e.target.closest('#clsCard')){ refreshClsTip(); document.getElementById('clsTip').style.display='block'; } });
cardsEl.addEventListener('mouseout', function(e){ if(e.target.closest('#clsCard')){ document.getElementById('clsTip').style.display='none'; } });
cardsEl.addEventListener('click', function(e){ if(e.target.closest('#clsCard')){ refreshClsModal(); document.getElementById('clsModal').style.display='flex'; } });
</script>
<script>
// ---- 界面语言（i18n）----
// 页面默认中文渲染；英文模式 = 服务端 renderLogViewerEN 已把静态文案与 JS 构建串翻成英文，
// 本脚本只负责 alert/confirm/prompt 里的中文（服务端够不着的浏览器弹窗）。
// 切换语言 POST /__uilang 写 program-settings.txt（程序设置，热生效），随后整页刷新。
var I18N = {
  '确定删除「': 'Delete "', '」？此操作不可恢复。': '"? This cannot be undone.',
  '再次确认：真的要删除「': 'Confirm again: really delete "', '」吗？': '"?',
  '删除中…': 'Deleting…', '已删除 ': 'Deleted ',
  '请先选择要删除的配置': 'Pick a config to delete first',
  '确定清空所有累计统计？（含最近完成的流列表；在途流与流编号不清）': 'Clear all cumulative stats? (including the finished-streams list; in-flight streams and stream numbering are kept)',
  '新建配置文件名（无需 .json 后缀）：': 'New config file name (no .json suffix needed):',
  '重命名哪个配置（输入文件名）：': 'Rename which config (enter file name):',
  '将「': 'Rename "', '」重命名为（无需 .json 后缀）：': '" to (no .json suffix needed):',
  '下载失败: ': 'Download failed: ', '设置失败: ': 'Setting failed: ',
  '失败: ': 'Failed: '
};
function t(s){
  if(document.documentElement.lang !== 'en') return s;
  if(I18N[s] !== undefined) return I18N[s];
  var r = s, hit = false;
  for (var k in I18N){ if(r.indexOf(k) >= 0){ r = r.split(k).join(I18N[k]); hit = true; } }
  return hit ? r : s;
}
var __alert = window.alert.bind(window), __confirm = window.confirm.bind(window), __prompt = window.prompt.bind(window);
window.alert = function(s){ return __alert(t(String(s))); };
window.confirm = function(s){ return __confirm(t(String(s))); };
window.prompt = function(s, d){ return __prompt(t(String(s)), d); };
(function(){
  var sel = document.getElementById('langSel');
  sel.value = document.documentElement.lang === 'en' ? 'en' : 'zh';
  sel.onchange = async function(){
    try{
      const r = await fetch('/__uilang', {method:'POST', headers:{'content-type':'application/json'}, body:JSON.stringify({lang: sel.value})});
      if(r.ok){ location.reload(); } else { alert('Failed: ' + await r.text()); }
    }catch(e){ alert('Failed: ' + e); }
  };
})();
</script>
</body>
</html>`

// enHTMLRepl static copy mapping (Chinese → English). Replacement runs by descending key length,
// so short words (e.g. 「缓存命中」) can't pre-emptively truncate long sentences (e.g. 「缓存命中明细（按真实上游模型）」).
var enHTMLRepl = [][2]string{
	{`<html lang="zh">`, `<html lang="en">`},
	{`<title>Proxy429 控制台</title>`, `<title>Proxy429 Console</title>`},
	{`<div class="tab active" data-tab="status">状态</div>`, `<div class="tab active" data-tab="status">Status</div>`},
	{`<div class="tab" data-tab="logs">日志</div>`, `<div class="tab" data-tab="logs">Logs</div>`},
	{`<div class="tab" data-tab="config">配置</div>`, `<div class="tab" data-tab="config">Config</div>`},
	{`关闭此标签页即隐藏 · 代理继续运行`, `Closing this tab only hides the console · the proxy keeps running`},
	{`>文档</button>`, `>Docs</button>`},
	{`>语言`, `>Language`},
	{`⚪ 连接中`, `⚪ Connecting`},
	{`⚠ 系统代理 <span id="proxyNoteAddr"></span> 未排除回环地址（NO_PROXY），Codex 会报 503；Claude Code / Grok Build 不受影响`, `⚠ System proxy <span id="proxyNoteAddr"></span> does not exclude loopback (NO_PROXY); Codex may report 503. Claude Code / Grok Build are unaffected`},
	{`⚠ 配置未生效：<span id="cfgErrorText"></span> 代理正在用抢救出的默认配置运行，不转发任何请求`, `⚠ Config not in effect: <span id="cfgErrorText"></span> The proxy is running on salvaged defaults and forwards nothing`},
	{`>去配置页修复</button>`, `>Fix on the Config tab</button>`},
	{`title="本次运行不再显示"`, `title="Hide for this run"`},
	{`>清空统计</button>`, `>Clear stats</button>`},
	{`保留完成流: `, `Keep finished: `},
	{`>设置</button>`, `>Set</button>`},
	{`流 <span id="streamsCount"`, `Streams <span id="streamsCount"`},
	{`自动跟踪最新`, `Auto-track latest`},
	{`预览最多 `, `Preview at most `},
	{` 个</label>`, `</label>`},
	{`<th>token 入/出<span class="thq" title="该流的总输入 / 输出 tokens（输入 = input + 缓存读 + 缓存写），括号里是该流字节数。在途时显示头部/尾部已到达的数值，完成后才准确；未收到的一侧显示 -（如被下游取消的流 107k/-）">?</span></th>`, `<th>token in/out<span class="thq" title="This stream's total input / output tokens (input = input + cache read + cache write); the parentheses carry that stream's byte count. In flight it shows what the head/tail has delivered so far and is exact only once finished; a side never received shows - (e.g. 107k/- for a stream cancelled by the downstream)">?</span></th>`},
	{`<th>总时间<span class="thq" title="已完成的流：从收到下游请求到把响应全部发回下游的耗时。在途的流：从收到下游请求到现在的累计耗时">?</span></th>`, `<th>Total<span class="thq" title="Finished streams: the time from receiving the downstream request to sending the whole response back. In-flight streams: the elapsed time from receiving the downstream request until now">?</span></th>`},
	{`<th>状态码</th>`, `<th>HTTP</th>`},
	{`<th>缓存命中</th>`, `<th>Cache hit</th>`},
	{`<th>缓存年龄`, `<th>Cache age`},
	{`<th>首字</th>`, `<th>TTFT</th>`},
	{`<th>结束<span class="thq" title="已完成的流显示结束时刻。在途的流：还没有任何字节发回客户端时显示当前归属的尝试次数 [尝试N]，有一个字返回后变成 [在途]">?</span></th>`, `<th>End<span class="thq" title="Finished streams show the finish time. In-flight streams: until any byte reaches the client, the attempt number the stream currently belongs to shows as [attempt N]; once one byte is returned it becomes [in flight]">?</span></th>`},
	{`<span id="flightViewKind">输出</span>`, `<span id="flightViewKind">Output</span>`},
	{`<span id="flightViewTitle">输出查看</span>`, `<span id="flightViewTitle">Output viewer</span>`},
	{`>看请求体</button>`, `>Request body</button>`},
	{`>显示原始</button>`, `>Show raw</button>`},
	{`>下载请求体</button>`, `>Download request</button>`},
	{`>下载输出</button>`, `>Download output</button>`},
	{`>交互式JSON</button>`, `>Interactive JSON</button>`},
	{`>关闭</button>`, `>Close</button>`},
	{`>[在途]</span>`, `>[in flight]</span>`},
	{`· 在途 `, `· running `},
	{`· 完成 `, `· finished `},
	{`· 共 `, `· `},
	{` 行'`, ` rows'`},
	{`'在途流预览'`, `'In-flight preview'`},
	{`'暂无在途流。'`, `'No streams in flight.'`},
	{`'点击上方任意一行查看该流的内容。'`, `'Click any row below to inspect that stream.'`},
	{` 行 · 滚轮翻历史，自动滚到底 `, ` lines · scroll for history, auto-scrolls to bottom `},
	{`（内存仅留最近 500 行，新的覆盖旧的；不会随时间堆积。落盘日志另看 log_file）`, `(memory keeps only the latest 500 lines, new overwrites old; no unbounded growth. On-disk logs: see log_file)`},
	{`>清空日志</button>`, `>Clear logs</button>`},
	{`缓存命中明细（按真实上游模型）`, `Cache-hit details (by real upstream model)`},
	{`'缓存命中明细 · 流系列 '`, `'Cache-hit details · stream series '`},
	{`'（共 '`, `' ('`},
	{`' 个流）'`, `' streams)'`},
	{`'<div style="color:#888">加载中…</div>'`, `'<div style="color:#888">Loading…</div>'`},
	{`'<div style="color:#888">加载失败: '`, `'<div style="color:#888">Load failed: '`},
	{`title="点击查看该流系列（含所有前置流）的缓存命中明细"`, `title="Click for the cache-hit details of this stream series (including all predecessors)"`},
	{`'<div style="color:#888">该流已不在保留列表中</div>'`, `'<div style="color:#888">This stream is no longer in the kept list</div>'`},
	{`'<div style="color:#888;margin-top:10px">更早的 #'`, `'<div style="color:#888;margin-top:10px">Earlier #'`},
	{`' 已不在保留列表中，未计入</div>'`, `' is no longer in the kept list and is not counted</div>'`},
	{`重试明细（按路由目标模型）`, `Retry details (by routed target model)`},
	{`>分类器明细 <span`, `>Classifier details <span`},
	{`配置文件: `, `Config file: `},
	{`>刷新列表</button>`, `>Refresh list</button>`},
	{`>新建</button>`, `>New</button>`},
	{`>重命名</button>`, `>Rename</button>`},
	{`>删除</button>`, `>Delete</button>`},
	{`>保存并重载</button>`, `>Save & reload</button>`},
	{`>仅重载（不改动文件）</button>`, `>Reload only (file untouched)</button>`},
	{`>预览 lazyApply 生效后 JSON</button>`, `>Preview JSON after lazyApply</button>`},
	{`>复制到编辑框</button>`, `>Copy to editor</button>`},
	{`>关闭预览</button>`, `>Close preview</button>`},
	{`只读预览，不写入文件。展示每个路由类结构在补上 lazyApply 默认值后的样子；局部显式值优先，noLazyApply:true 的对象保持不变。search_fallback 只显示自身值，命中路由的 claudeSearch* 覆盖在运行时叠加。`, `Read-only preview; nothing is written. Shows each route-like object after lazyApply defaults are filled in: an explicit local value wins, and noLazyApply:true objects stay untouched. search_fallback shows only its own values; a matched route's claudeSearch* overlay is applied at runtime.`},
	{`'预览中…'`, `'Previewing…'`},
	{`'已按 lazyApply 展开'`, `'Expanded with lazyApply'`},
	{`已复制到编辑框（尚未保存）`, `Copied to the editor (not saved yet)`},
	{`一键配置客户端:`, `Setup client:`},
	{`选中哪个就显示它的命令；上下文窗口与压缩阈值对该工具生效，两行命令按上方编辑框实时生成，在对应终端粘贴回车即运行`, `Only the selected client is shown; the context window and compact threshold apply to that client, and both commands are generated live from the editor above. Paste into the matching terminal and press Enter`},
	{`说明与细节`, `Details and notes`},
	{`Codex 一键配置 —— 地址取自 responses_listen，模型名使用 Codex 内置（不写死）`, `Codex one-line setup - address from responses_listen; model names built into Codex (not pinned)`},
	{`当前配置没有 responses_listen，Responses API 监听口未启用。要为本配置增加 Responses API 功能吗？`, `This config has no responses_listen — the Responses API listener is off. Add Responses API support to this config?`},
	{`>是，添加并保存</button>`, `>Yes, add & save</button>`},
	{`会在上方 JSON 的 "listen" 行后加一行 "responses_listen": "127.0.0.1:8081"（端口可改）并立即保存；监听口随保存即时启动，不用重启代理。`, `Adds a line "responses_listen": "127.0.0.1:8081" (port editable) after the "listen" line in the JSON above and saves immediately; the listener starts on save, no proxy restart needed.`},
	{`上下文窗口: `, `Context window: `},
	{`压缩阈值%: `, `Compact threshold %: `},
	{`title="写进所选编程工具的上下文窗口（tokens）；切换工具时填入该工具的默认值，手改后保留"`, `title="Context window (tokens) written into the selected coding client; switching clients fills in that client's default, hand-edited values are kept"`},
	{`title="上下文用到该百分比时自动压缩（95 = 用到 95% 触发）；切换工具时填入该工具的默认值，手改后保留"`, `title="Auto-compact when context usage reaches this percentage (95 = trigger at 95%); switching clients fills in that client's default, hand-edited values are kept"`},
	{`Windows（PowerShell）`, `Windows (PowerShell)`},
	{`macOS / Linux（终端）`, `macOS / Linux (Terminal)`},
	{`>复制</button>`, `>Copy</button>`},
	{`命令从本代理拉取按当前配置烤好的脚本并直接执行（免交互、免官方登录、token 占位——真实 key 由上面路由的 api 注入）；脚本先备份再改写 ~/.codex/config.toml，命令只有两个动作：写入代理配置与还原配置。「写入代理配置」把 config.toml 当作全新安装重建：只保留权限类顶层键（approval_policy、approvals_reviewer、sandbox_mode、permission_profile）与权限/信任段（[projects.*]、[windows]、[sandbox_workspace_write]、[permissions.*]、[permission_profiles.*]），写入本代理的 provider 接法（含 forced_login_method = "api"）、共享的窗口设置（顶层 model_context_window = 上下文窗口，model_auto_compact_token_limit = floor(上下文窗口 × 压缩阈值 / 100)）以及联网开关（顶层 web_search = "live"，provider 段 supports_standalone_web_search = true）；model、model_catalog_json、其它 model_providers、[tui]/[mcp_servers] 等客户端状态段一律丢弃——配置里不会留下旧模型名或旧 provider。脚本绝不写任何模型名，也不写 model_catalog_json：Codex 始终使用它自己版本内置的模型名与内置默认模型；联网由上述开关打开，Codex 的原生联网搜索会把自己的 web.run 工具交给模型，并把搜索请求发到本代理的 POST /v1/alpha/search。旧版本脚本写过的 proxy429-models.json 由脚本清理；用户自己的模型目录文件（含该路径上原有的文件）原样保留，重跑与还原都不碰，重跑改写前的 config.toml 另存为 backup-proxy429/config.toml.prev。聊天记录在 sessions/ 与 sqlite 状态文件里不受影响。选「还原配置」得到的是首次安装前的完整还原（安装后的手动改动会一并丢弃）。上下文窗口与压缩阈值取上方的共享设置；改了 responses_listen 点「保存并重载」后监听口即按新地址生效，命令跟着变。`, `The command pulls a script baked for the current config from this proxy and runs it directly (non-interactive, no official login, token placeholder — the real key is injected by the route's api above); the script backs up before rewriting ~/.codex/config.toml, and offers exactly two actions: write the proxy config and restore the config. "Write proxy config" rebuilds config.toml as a fresh install: only permission-related top-level keys (approval_policy, approvals_reviewer, sandbox_mode, permission_profile) and permission/trust sections ([projects.*], [windows], [sandbox_workspace_write], [permissions.*], [permission_profiles.*]) survive, plus this proxy's provider wiring (including forced_login_method = "api"), the shared window settings (top-level model_context_window = context window and model_auto_compact_token_limit = floor(context window × compact threshold / 100)), and the internet switches (top-level web_search = "live" and the provider's supports_standalone_web_search = true); model, model_catalog_json, other model_providers and client-state sections such as [tui]/[mcp_servers] are dropped — no old model pin or old provider is left behind. The script never writes any model name and never writes model_catalog_json: Codex always uses its own release's built-in model names and its built-in default model; internet access is opened by those switches, and Codex's native web search hands its own web.run tool to the model and sends search requests to this proxy's POST /v1/alpha/search. A proxy429-models.json left by an older script version is cleaned up by the script; the user's own catalog files (including a pre-existing file at that path) are left byte-identical through rerun and restore, and the file before each rerun's rewrite is saved as backup-proxy429/config.toml.prev. Chat history in sessions/ and the sqlite state files is unaffected. "Restore config" returns the exact state from before the first install (manual edits made after installation are lost). The context window and compact threshold come from the shared settings above; after changing responses_listen and clicking "Save & reload", the listener takes effect at the new address and the commands follow.`},
	{`Grok 一键配置 —— 地址取自 responses_listen；只写地址、开关与窗口设置，模型名保持 Grok 原生`, `Grok one-line setup - address from responses_listen; writes the address, switches and window settings only, model names stay native to Grok`},
	{`操作: <select id="grokAction">`, `Action: <select id="grokAction">`},
	{`>写入代理配置（使用编程工具内置的模型名）</option>`, `>Write proxy config (using the coding client's built-in model names)</option>`},
	{`Claude Code 一键配置 —— 地址取自 listen（Anthropic 口），模型名使用 Claude Code 内置（不写死）`, `Claude Code one-line setup - address from listen (the Anthropic port); model names built into Claude Code (not pinned)`},
	{`（还原默认 Claude Code 配置）`, `(Restore default Claude Code config)`},
	{`配置的 listen 无效，无法生成命令（改好 listen 或选「还原配置」）`, `The config listen is invalid, cannot generate commands (fix listen or choose Restore config)`},
	{`命令从本代理拉取按当前配置烤好的脚本并直接执行（安装免交互；Claude Code 用 ANTHROPIC_AUTH_TOKEN，代理不校验它，真实 key 由上面路由的 api 注入）。脚本写环境变量而不是配置文件：Windows 写用户级变量（新开任意终端生效，含 cmd/PowerShell/Git Bash）；macOS/Linux 往当前 shell 的启动脚本（~/.zshrc、~/.bashrc 或 ~/.profile）追加一段带标记的 export 块（新开终端或 source 后生效）。命令只有两个动作：写入代理配置与还原配置。「写入代理配置」写 ANTHROPIC_BASE_URL（上面 listen 的地址）、ANTHROPIC_AUTH_TOKEN=proxy429 占位，以及 CLAUDE_CODE_AUTO_COMPACT_WINDOW = floor(上下文窗口 × 压缩阈值 / 100)（上方的共享设置）。脚本绝不写 ANTHROPIC_MODEL：Claude Code 使用自己内置的模型名；若该变量已设置，脚本只打印一行警告、原样保留（旧版本脚本写过的值会随它的块被移除）。「还原配置」得到的命令会先确认再撤销：Windows 恢复首次安装前记录的用户级取值（base URL、token、窗口三个变量，安装后手改过的值不动），macOS/Linux 只删除这段带标记的块、启动脚本其他行原样保留。若设置了 ANTHROPIC_API_KEY，Claude Code 可能改用 x-api-key 认证，只认 Authorization: Bearer 的上游（如火山方舟）会返回 401——脚本会提示但不会替你改动。改了 listen 点「保存并重载」后地址即生效，命令跟着变。`, `The command pulls a script baked for the current config from this proxy and runs it directly (the install runs without prompts; Claude Code authenticates with ANTHROPIC_AUTH_TOKEN, which the proxy does not verify — the real key is injected by the route api above). The script writes environment variables, not config files: on Windows it sets User-scope variables (effective in any new terminal, including cmd/PowerShell/Git Bash); on macOS/Linux it appends a marked export block to the current shell startup file (~/.zshrc, ~/.bashrc or ~/.profile; effective in new terminals or after source). There are exactly two actions: write the proxy config and restore the config. "Write proxy config" sets ANTHROPIC_BASE_URL (the listen address above), the placeholder ANTHROPIC_AUTH_TOKEN=proxy429, and CLAUDE_CODE_AUTO_COMPACT_WINDOW = floor(context window × compact threshold / 100) (the shared settings above). The script never writes ANTHROPIC_MODEL: Claude Code uses its own built-in model names; if that variable is already set, the script prints a one-line warning and leaves it untouched (a value written by an earlier script version goes away with its block). "Restore config" asks for confirmation first: Windows restores the User-scope values recorded before the first install (the three variables base URL, token, window; values edited by hand after installation are left alone), macOS/Linux only removes the marked block and keeps every other line of the startup file. If ANTHROPIC_API_KEY is set, Claude Code may authenticate with x-api-key, and upstreams that accept only Authorization: Bearer (such as Volcengine ARK) return 401 — the script warns but never changes it for you. After changing listen and clicking Save & reload the address takes effect and the commands follow.`},
	{`（还原默认 Grok 配置）`, `(Restore default Grok config)`},
	{`title="勾选后脚本还会把 [compaction.pruning] 的 retained 设为 &quot;after_request&quot;（低于半个上下文窗口的请求不再重写已存历史）：缓存的前缀得以保留。取消勾选则反过来：删掉脚本写过的 retained（表里只剩它时整张表一并去掉，别的键不动）。命令总是显式带 cache=1 或 cache=0，所以这个勾选随时可以来回切，重跑一次命令、新开 Grok 会话即生效。写入代理配置本身还会把 [features] remote_fetch 置为 false（启动不拉模型列表，保留 Grok 内置目录）"`, `title="When checked the script also sets [compaction.pruning] retained to &quot;after_request&quot; (requests below half the context window stop rewriting the saved history): the cached prefix survives. Unchecking does the reverse: the retained this script writes is removed (the whole table goes when nothing else is left in it; other keys stay). The command always carries cache=1 or cache=0 explicitly, so the box can be toggled at any time — re-run the command and start a new Grok session. The install itself also sets [features] remote_fetch = false (no model-list fetch at startup; the built-in catalog is kept)"`},
	{`> 缓存友好</label>`, `> Cache-friendly</label>`},
	{`命令从本代理拉取按当前配置烤好的脚本并直接执行（安装免交互、token 占位——真实 key 由上面路由的 api 注入）；脚本先备份再改写 ~/.grok/config.toml（目录随 GROK_HOME），命令只有两个动作：写入代理配置与还原配置；选「还原配置」得到的命令会先确认、再把首次安装前的备份还原回去（整份文件回到安装前状态，安装后的手动改动会一并丢弃）。脚本不写默认模型：[endpoints] 表的 xai_api_base_url 指向本代理——聊天与 Grok 内置联网搜索的子请求都发往这里（本代理把搜索翻译成上游原生搜索），所有模型配置（含内置模型与未来版本新增、脚本没见过的 id）都跟随它，客户端升级后原生 grok 模型仍走本代理、无需重跑。脚本绝不写 models_base_url：实测（Grok Build 1.0.100）只要该键存在，Grok 就跳过内置模型目录，/model 菜单一个模型都不列，任何 [endpoints] 下的 models_base_url（含旧版本脚本写过的）都会被删除。[features] 表的 remote_fetch 置为 false：启动不再拉取模型列表，Grok 保留自己版本的内置模型目录，/model 菜单显示原生 grok 名（随客户端升级自动更新），本代理用 routes 的 pattern 匹配这些原生名完成路由。窗口设置：脚本把 [session] 的 auto_compact_threshold_percent 写成压缩阈值，并对 grok models 列出的每个内置模型写 [model."<id>"] context_window = 上下文窗口（已有的同名表只改/补 context_window，其它键保留；缺的表按列出顺序追加）；列不出模型（grok 未安装或执行失败）时只写会话级阈值并明确警告，Grok 升级后新增的模型不在这次的列表里，重跑一次即可补上。旧版本脚本写过的 [model.*] 条目与 [models] default/web_search 会在首次用本版本时清理：备份里原有的同名设置会被恢复，default_reasoning_effort 等其它键不动。XAI_API_KEY 只是占位（Grok 会把它带在请求上，代理不校验）：Windows 脚本在未设置时把占位值 proxy429 持久化到用户环境变量，macOS/Linux 脚本在未设置时把带标记的 export 块写进当前 shell 的启动脚本（~/.zshrc、~/.bashrc 或 ~/.profile；新终端生效，当前终端要 source 或重开），两边的还原配置都会撤掉它——没有这个变量 Grok 首次启动会弹 grok.com 登录窗。勾选「缓存友好」后脚本还会把 [compaction.pruning] 的 retained 设为 "after_request"（已有该表则只改这一个键，没有则追加该表）：低于半个上下文窗口的请求不再重写已存历史，缓存的前缀得以保留。取消勾选则删掉脚本写过的这个 retained（表里只剩它时整张表去掉，其它键保留），所以这个勾选可以随时来回切，重跑一次命令、新开一个 Grok 会话即生效。会话早期标题刷新的缓存问题由代理端修复（配置项 fixGrokTitleToolsMiss），无需脚本配置。改了 responses_listen 点「保存并重载」后监听口即按新地址生效，命令跟着变。`, `The command pulls a script baked for the current config from this proxy and runs it directly (the install runs without prompts; token placeholder — the real key is injected by the route's api above); the script backs up before rewriting ~/.grok/config.toml (directory follows GROK_HOME), and offers exactly two actions: write the proxy config and restore the config; "Restore config" asks for confirmation, then puts the pre-install backup back (the whole file returns to its pre-install state; edits made after installation are lost). The script sets no default model: [endpoints] xai_api_base_url points at this proxy — both the chat lane and Grok's built-in web-search sub-requests go there (this proxy translates the search into the upstream's native search) — and every model config (built-ins included, and ids a future release adds that the script has never seen) follows it, so native grok models stay on this proxy across client upgrades with no re-run. The script never writes models_base_url: measured with Grok Build 1.0.100, the key's mere presence makes Grok skip its built-in catalog and the /model picker lists no models at all; any [endpoints] models_base_url (including one written by earlier script versions) is deleted. [features] remote_fetch is set to false: the startup model-list fetch stops, Grok keeps its own release's built-in catalog, the /model menu shows native grok names (updated automatically with client upgrades), and this proxy routes those native names via the routes patterns. Window settings: the script writes [session] auto_compact_threshold_percent = the compact threshold, and for every built-in model listed by grok models writes [model."<id>"] context_window = the context window (an existing table with that name has only context_window changed or added and keeps its other keys; missing tables are appended in listing order); when the models cannot be listed (grok not installed or the command fails) it writes only the session-level threshold and warns explicitly, and models added by a Grok upgrade are not in that listing — rerun once to cover them. [model.*] entries and [models] default/web_search written by earlier script versions are cleaned up on the first run of this version: a same-named setting the backup also had is restored, and other keys such as default_reasoning_effort are left untouched. XAI_API_KEY is only a placeholder (Grok attaches it to its requests; the proxy does not verify it): when it is unset the Windows script persists proxy429 at User scope, and the macOS/Linux script writes a marked export block into the current shell's startup file (~/.zshrc, ~/.bashrc or ~/.profile; effective in new terminals, so source it or reopen the terminal otherwise), and Restore removes both again. Without this variable Grok opens its grok.com sign-in window on first launch. With "Cache-friendly" checked the script also sets [compaction.pruning] retained to "after_request" (an existing table has only that key rewritten; otherwise the table is appended): requests below half the context window stop rewriting the saved history, so the cached prefix survives. Unchecking removes the retained this script wrote (and drops the table when only it was left; other keys survive), so the box can be toggled at any time — re-run the command and start a new Grok session for it to take effect. The early-session title refresh's cache miss is fixed proxy-side (config key fixGrokTitleToolsMiss); no script setting is needed. After changing responses_listen and clicking "Save & reload", the listener takes effect at the new address and the commands follow.`},
	{`选择要删除的配置（当前生效的配置不可删除）：`, `Pick a config to delete (the active one cannot be deleted):`},
	{`>取消</button>`, `>Cancel</button>`},
	{`>确认删除</button>`, `>Confirm delete</button>`},
	{`协议来源：橙 [Anthropic] = Anthropic 口原生流量、紫 [translate] = Responses 口翻译成 Anthropic、琥珀 [chat] = Chat Completions 口翻译成 Anthropic。名后 [值] = 实际发给上游的思考配置最短形态，其颜色 = 词汇口径（思考是针对上游的：上游收到的都是 Anthropic 格式）——橙 = Anthropic thinking（直连原样或翻译映射后）。值：关 = thinking 关或 effort none/off；开 N = enabled+budget_tokens N；adaptive = 自适应无档；low/high/max 等档位词 = adaptive 的 effort；无 [值] = 请求体未带思考字段`, `Protocol: orange [Anthropic] = native Anthropic-port traffic, purple [translate] = Responses port translated to Anthropic, amber [chat] = Chat Completions port translated to Anthropic. The [value] after the name = shortest form of the thinking config actually sent upstream; its color = vocabulary (thinking targets the upstream: upstreams always receive Anthropic format) — orange = Anthropic thinking (direct or translated). Values: off = thinking off or effort none/off; on N = enabled+budget_tokens N; adaptive = adaptive without level; low/high/max etc = effort of adaptive; no [value] = request carried no thinking field`},
	{`按会话+路由并沿消息链（#N<-M 的前置关系）追踪缓存年龄：一条流开始时缓存刚被它写入，显示距现在的时长（m:ss 递增）。当下一条沿链续写的流开始时（它的前置就是这条流），这条完成行冻结为方括号（如 [4:32]），数字是旧缓存被刷新那一刻的年龄；那条在途流开始转发后（返回第一个字）也显示同一个冻结的方括号；在途流完成后旧行保留方括号并转为灰色，新行接替递增。还没有任何流接续它的完成行保持递增、不转灰。与消息链无关的旁路请求（[Title]/[Compact]/[Search]/[count_tokens] 等）和没有会话标识的请求显示 -。上游缓存真实存活期是动态的——点击「缓存命中」卡片，弹窗内有各上游（按 URL+模型归类）实测的缓存存活时间可对照`, `Cache age is tracked per session+route along the message lineage (the #N<-M predecessor chain): a stream writes the cache when it starts, so its row counts up from there (m:ss). When the next stream extending the chain starts (whose predecessor is this row), the finished row freezes into brackets (e.g. [4:32]) showing the old cache's age at that refresh moment; the in-flight row shows the same frozen bracket once forwarding starts (first byte returned); when that stream archives, the old row keeps its bracket in grey and the new row starts counting. A finished row that no stream has continued yet keeps counting and stays in the normal color. Side calls unrelated to the message chain ([Title], [Compact], [Search], [count_tokens], ...) and requests without a session marker show "-". Real upstream cache lifetime is dynamic — click the Cache-hit card for measured lifetimes per upstream (grouped by URL+model)`},
	{`全局流式化 convertAlltoStream`, `Global stream-ification: convertAlltoStream`},
	{`Responses API 监听口 responses_listen`, `Responses API listener: responses_listen`},
	{`路由与能力兜底`, `Routing & capability fallbacks`},
	{`参数速查`, `Parameter cheat sheet`},
	{`pattern 顺序`, `Pattern order`},
	{`图片多模态`, `Image multimodality`},
	{`增强搜索 enhance_search`, `Enhanced search: enhance_search`},
	{`缓存命中`, `Cache hit`},
	{`统计字段`, `Stats fields`},
	{`流查看`, `Stream viewer`},
	{`配置管理`, `Config management`},
	{`访问控制`, `Access control`},
	{`>参数</th>`, `>Parameter</th>`},
	{`>配在哪儿</th>`, `>Where</th>`},
	{`>作用</th>`, `>Effect</th>`},
	{`>搭配 / 互斥</th>`, `>Pairs / conflicts</th>`},
	{`routes[] 条目`, `routes[] entry`},
	{`标记上游不支持图片`, `Marks the upstream as image-incapable`},
	{`标记上游不支持搜索`, `Marks the upstream as search-incapable`},
	{`支持搜索时对独立搜索子代理请求注入摘要指令（单请求模式）`, `When search is supported, inject the summary instruction into standalone search sub-agent requests (single-request mode)`},
	{`声明目标模型的思考形态：auto（默认，按客户端 model 名查表）/ adaptive / budget`, `Declares the target model's thinking shape: auto (default, looked up by client model name) / adaptive / budget`},
	{`图片兜底上游`, `Image fallback upstream`},
	{`搜索兜底上游`, `Search fallback upstream`},
	{`顶层`, `Top level`},
	{`'🟢 流式中'`, `'🟢 Streaming'`},
	{`'🟡 等待首字节'`, `'🟡 Waiting for first byte'`},
	{`'⚪ 空闲'`, `'⚪ Idle'`},
	{`'🔴 已断开（代理可能已退出）'`, `'🔴 Disconnected (the proxy may have exited)'`},
	{`('配置: '+d.currentCfg)`, `('Config: '+d.currentCfg)`},
	{`card('活跃/等待', d.active + ' / ' + d.waiting)`, `card('Active / Waiting', d.active + ' / ' + d.waiting)`},
	{`>活跃度</button>`, `>Activity</button>`},
	{`>活跃度</div>`, `>Activity</div>`},
	{`>请求次数</button>`, `>Requests</button>`},
	{`>输入+输出</button>`, `>In+Out</button>`},
	{`>输出</button>`, `>Output</button>`},
	{` 请求 · 输入 `, ` req · in `},
	{` · 输出 `, ` · out `},
	{`card('发给上游', fmtBytes(d.bytesUp))`, `card('To upstream', fmtBytes(d.bytesUp))`},
	{`card('上游返回', fmtBytes(d.bytesDown))`, `card('From upstream', fmtBytes(d.bytesDown))`},
	{`<div class="k">缓存命中</div>`, `<div class="k">Cache hit</div>`},
	{`card('输入（未命中）', fmtNum(d.inputTokens), '未命中缓存的新鲜输入 token（中断的流不计入）；总输入 = 未命中 + 缓存读取 + 缓存写入，与各流 token 列「入」同构成')`, `card('Input (uncached)', fmtNum(d.inputTokens), 'Fresh input tokens that missed the cache (interrupted streams excluded). Total input = uncached + cache read + cache write, the same composition as the per-stream token in/out "in" column.')`},
	{`card('输出', fmtNum(d.outputTokens))`, `card('Output', fmtNum(d.outputTokens))`},
	{`<div class="k">重试</div>`, `<div class="k">Retries</div>`},
	{`<div class="k">分类器</div>`, `<div class="k">Classifier</div>`},
	{`card('首字', (d.avgFirstByte/1000).toFixed(2)+'s')`, `card('TTFT', (d.avgFirstByte/1000).toFixed(2)+'s')`},
	{`return f.status?f.status:'响应';`, `return f.status?f.status:'Response';`},
	{`return '等待';`, `return 'Waiting';`},
	{`return '路由';`, `return 'Routing';`},
	{`return '请求';`, `return 'Request';`},
	{`var tags = ['','[Pattern]','[分类器]','[Fast]','[多模态]','[搜索]'];`, `var tags = ['','[Pattern]','[Classifier]','[Fast]','[Multimodal]','[Search]'];`},
	{`'<td><span style="color:#d7ba7d">[尝试' + (f.attempt||1) + ']</span></td>'`, `'<td><span style="color:#d7ba7d">[attempt ' + (f.attempt||1) + ']</span></td>'`},
	{`'<span style="color:#f48771">[剥' + f.stripped + ']</span>'`, `'<span style="color:#f48771">[strip ' + f.stripped + ']</span>'`},
	{`'<span style="color:#f48771">[剥'+f.stripped+']</span>'`, `'<span style="color:#f48771">[strip '+f.stripped+']</span>'`},
	{`(f.gaveUp?'[重试尽]':`, `(f.gaveUp?'[retries exhausted]':`},
	{`[无stop]`, `[no-stop]`},
	{`[空搜]`, `[empty-search]`},
	{`'<span style="color:#d7ba7d">[重试'+(f.attempts-1)+'次]</span>'`, `'<span style="color:#d7ba7d">[retried '+(f.attempts-1)+'x]</span>'`},
	{`text: '[已编辑思考（加密）]'`, `text: '[redacted thinking (encrypted)]'`},
	{`text:'[已编辑思考（加密）]'`, `text:'[redacted thinking (encrypted)]'`},
	{`'加载中…'`, `'Loading…'`},
	{`>加载中…</pre>`, `>Loading…</pre>`},
	{`'（该流无透传内容：失败/重试用尽/非流式）'`, `'(No proxied content for this stream: failed / retries exhausted / non-streaming)'`},
	{`'-- 流已结束 --'`, `'-- stream ended --'`},
	{`+' 个在途流'`, `+' in-flight stream(s)'`},
	{`margin-bottom:2px;flex:0 0 auto">流 #`, `margin-bottom:2px;flex:0 0 auto">Stream #`},
	{`'（请求体拉取失败）'`, `'(failed to fetch the request body)'`},
	{`'（该流请求体只剩截断版（前 256KB），不是完整 JSON，无法交互查看）'`, `'(Only a truncated copy (first 256KB) of this stream request body remains — not complete JSON, cannot browse interactively)'`},
	{`'（该流未记录请求体，可点「看输出[渲染]」再点回重试）'`, `'(No request body recorded for this stream; click Output [rendered] then back to retry)'`},
	{`'（该流暂无输出内容可交互查看）'`, `'(No output content for this stream to browse interactively yet)'`},
	{`'（内容不是 JSON 也不是 SSE 事件流，无法交互查看）'`, `'(Content is neither JSON nor an SSE event stream; cannot browse interactively)'`},
	{`'该流请求体只剩截断版（前 256KB），完整版未记录或已清空'`, `'Only a truncated copy (first 256KB) of this stream request body remains; the full version was not recorded or was purged'`},
	{`'该流未记录完整输出（无透传内容）'`, `'No full output recorded for this stream (no proxied content)'`},
	{`flightViewWhat==='req' ? '看输出[渲染]' : (flightViewWhat==='resp' ? '看输出[流式原始]' : (flightViewWhat==='raw' ? '看输出[非流式]' : '看请求体'))`, `flightViewWhat==='req' ? 'Output [rendered]' : (flightViewWhat==='resp' ? 'Output [raw stream]' : (flightViewWhat==='raw' ? 'Output [non-stream]' : 'Request body'))`},
	{`flightViewWhat==='req' ? '请求体' : (flightViewWhat==='resp' ? '输出[渲染]' : (flightViewWhat==='raw' ? '输出[流式原始]' : '输出[非流式]'))`, `flightViewWhat==='req' ? 'Request body' : (flightViewWhat==='resp' ? 'Output [rendered]' : (flightViewWhat==='raw' ? 'Output [raw stream]' : 'Output [non-stream]'))`},
	{`'（无法整理：输出不是 JSON 也不是可识别的 SSE 事件流；切回 输出[流式原始] 查看）'`, `'(Cannot assemble: the output is neither JSON nor a recognizable SSE event stream; switch back to Output [raw stream])'`},
	{`'（流未完整到达，以下是已到部分的整理）\n'`, `'(Stream incomplete; the assembly below covers only what has arrived)\n'`},
	{`down ? (flightViewWhat==='req' ? '[下游→代理]' : '[代理→下游]') : (flightViewWhat==='req' ? '[代理→上游]' : '[上游→代理]')`, `down ? (flightViewWhat==='req' ? '[client→proxy]' : '[proxy→client]') : (flightViewWhat==='req' ? '[proxy→upstream]' : '[upstream→proxy]')`},
	{`链路:下游<->代理`, `Link: client<->proxy`},
	{`链路:代理<->上游`, `Link: proxy<->upstream`},
	{`（该侧无记录，显示另一侧）`, `(no data for that side, showing the other)`},
	{`flightViewTree ? '退出交互' : '交互式JSON'`, `flightViewTree ? 'Exit tree' : 'Interactive JSON'`},
	{`textContent = '输出';`, `textContent = 'Output';`},
	{`'输出查看'`, `'Output viewer'`},
	{`flightViewRaw ? '显示解析' : '显示原始'`, `flightViewRaw ? 'Parsed' : 'Raw'`},
	{`>暂无数据</div>`, `>No data yet</div>`},
	{`>暂无重试</div>`, `>No retries yet</div>`},
	{`>模型</th>`, `>Model</th>`},
	{`>命中率</th>`, `>Hit rate</th>`},
	{`>命中token</th>`, `>Hit tokens</th>`},
	{`>写入token</th>`, `>Written tokens</th>`},
	{`>未命中token</th>`, `>Missed tokens</th>`},
	{`>输出token</th>`, `>Output tokens</th>`},
	{`>重试次数</th>`, `>Retries</th>`},
	{`缓存命中明细（按上游模型）`, `Cache-hit details (by upstream model)`},
	{`实测缓存时间（按上游 URL+模型）`, `Measured cache lifetime (by upstream URL+model)`},
	{`>缓存时间 ≥</th>`, `>Cache alive ≥</th>`},
	{`>缓存时间 &lt;</th>`, `>Cache alive &lt;</th>`},
	{`>≥形成<span`, `>≥ age<span`},
	{`>&lt;形成<span`, `>&lt; age<span`},
	{`>观测<span`, `>Samples<span`},
	{`重试明细（按路由目标模型）</div>`, `Retry details (by routed target model)</div>`},
	{`分类器明细（命中=无论是否分流/改写都计）`, `Classifier details (hits count regardless of rerouting or thinking rewrites)`},
	{`'改写占比 '`, `'rewrite share '`},
	{`>命中</td>`, `>Hits</td>`},
	{`>思考改写</td>`, `>Thinking rewrites</td>`},
	{`>合计</th>`, `>Total</th>`},
	{`'总计 '`, `'Total '`},
	{`'保存中…'`, `'Saving…'`},
	{`'已保存并重载'`, `'Saved & reloaded'`},
	{`'重载中…'`, `'Reloading…'`},
	{`'已重载'`, `'Reloaded'`},
	{`>失败: '`, `>Failed: '`},
	{`'失败: '+`, `'Failed: '+`},
	{`>列表已刷新</span>`, `>List refreshed</span>`},
	{`>刷新失败: '`, `>Refresh failed: '`},
	{`prompt('新建配置文件名（无需 .json 后缀）：')`, `prompt('New config file name (no .json suffix needed):')`},
	{`prompt('重命名哪个配置（输入文件名）：', sel.value)`, `prompt('Rename which config (enter file name):', sel.value)`},
	{`prompt('将「'+old+'」重命名为（无需 .json 后缀）：')`, `prompt('Rename "'+old+'" to (no .json suffix needed):')`},
	{`'新建中…'`, `'Creating…'`},
	{`'已新建并切换到 '`, `'Created and switched to '`},
	{`'重命名中…'`, `'Renaming…'`},
	{`'已重命名，当前 '`, `'Renamed; active: '`},
	{`'切换中…'`, `'Switching…'`},
	{`>已切换到 '`, `>Switched to '`},
	{`'列表已刷新'`, `'List refreshed'`},
	{`'刷新失败: '`, `'Refresh failed: '`},
	{`'新建中…'`, `'Creating…'`},
	{`'已新建并切换到 '`, `'Created and switched to '`},
	{`'重命名中…'`, `'Renaming…'`},
	{`'已重命名，当前 '`, `'Renamed; active: '`},
	{`'加载配置列表失败: '`, `'Failed to load the config list: '`},
	{`'当前目录下没有可删除的配置'`, `'No deletable configs in this directory'`},
	{`'设置中…'`, `'Setting…'`},
	{`'已设为 '`, `'Set to '`},
	{`'请先选择要删除的配置'`, `'Pick a config to delete first'`},
	{`'确定删除「'`, `'Delete "'`},
	{`'」？此操作不可恢复。'`, `'"? This cannot be undone.'`},
	{`'再次确认：真的要删除「'`, `'Confirm again: really delete "'`},
	{`'」吗？'`, `'"?'`},
	{`'删除中…'`, `'Deleting…'`},
	{`'已删除 '`, `'Deleted '`},
	{`'确定清空所有累计统计？（含最近完成的流列表；在途流与流编号不清）'`, `'Clear all cumulative stats? (including the finished-streams list; in-flight streams and stream numbering are kept)'`},
	{`'下载失败: '`, `'Download failed: '`},
	{`'设置失败: '`, `'Setting failed: '`},
	{`'失败: '`, `'Failed: '`},
	{`<span style="color:#9a9a9a">设置中…</span>`, `<span style="color:#9a9a9a">Setting…</span>`},
	{`<span class="ok">已设为 '`, `<span class="ok">Set to '`},
	{`title="下界数值形成至今的时长（m:ss 递增）。下界数值发生变化才重新起算；只新增支撑观测、数值不变时不重置；无下界观测时为 -"`, `title="How long the lower-bound value has stood (m:ss, increasing). Re-timed only when the lower-bound value changes; adding supporting observations with an unchanged value does not reset it; shown as - when there is no lower-bound observation"`},
	{`title="上界数值形成至今的时长（m:ss 递增）。上界数值发生变化（含被新存活观测否决定作废重测）才重新起算；只新增支撑观测、数值不变时不重置；无上界观测时为 -"`, `title="How long the upper-bound value has stood (m:ss, increasing). Re-timed when the upper-bound value changes (including being invalidated and re-measured after a new surviving observation refutes it); adding supporting observations with an unchanged value does not reset it; shown as - when there is no upper-bound observation"`},
	{`title="支撑当前上下界的观测条数。上下界交叉时（新观测否定旧界——上游缓存时间中途变化或被提前驱逐），被否一侧作废重测，观测次数同步归零重计"`, `title="Number of observations supporting the current bounds. When the bounds cross (a new observation refutes the old bound — the upstream cache lifetime changed mid-way or entries were evicted early), the refuted side is discarded and re-measured, and its observation count resets to zero"`},
	{`>已复制，' + hint + '`, `>Copied — ' + hint + '`},
	{`>复制失败: '+e+'（可手动选中命令复制）`, `>Copy failed: '+e+' (select the command manually to copy)`},
	{`'粘贴到 PowerShell 窗口回车即运行'`, `'paste into a PowerShell window and press Enter'`},
	{`'粘贴到终端回车即运行'`, `'paste into a terminal and press Enter'`},
	{`'（Responses API 未启用：点上方「是，添加并保存」后这里才会生成命令）'`, `'(Responses API is off: commands appear here after you click "Yes, add & save" above)'`},
	{`'（同上）'`, `'(same as above)'`},
	{`⛔ <b>错误</b>`, `⛔ <b>Error</b>`},
	{`🔍 搜索结果`, `🔍 Search results`},
	{`'（请求体超长，仅保留前 256KB）\n'`, `'(Request body too long; only the first 256KB kept)\n'`},
	{`'（仅显示前 256KB，点「下载请求体」获取完整）\n'`, `'(Showing the first 256KB only; click "Download request" for the full body)\n'`},
	{`'（请求体非完整 JSON，按原文显示）\n'`, `'(Request body is not complete JSON; shown verbatim)\n'`},
	{`（未解析出内容，切到 输出[流式原始] 查看）`, `(Nothing parsed; switch to Output [raw stream] to view)`},
	{`（未解析出内容，点「显示原始」查看）`, `(Nothing parsed; click "Raw" to view)`},
	{`(isArr?' 项':' 键')`, `(isArr?' items':' keys')`},
	{`'<div style="color:#9a9a9a;margin-bottom:2px">流 #'`, `'<div style="color:#9a9a9a;margin-bottom:2px">Stream #'`},
	{`>配置 JSON 暂无法解析，命令保持上次有效内容</span>`, `>Config JSON is temporarily unparseable; commands keep the last valid content</span>`},
	{`⚠ pattern 不允许全字叫 "' + reservedName + '"（* 兜底路由与 fast 通道的保留名），撞名的路由不生效，请改名`, `⚠ A pattern must not be exactly "' + reservedName + '" (reserved names for the * catch-all route and the fast lane) — a colliding route does not take effect; please rename it`},
	{`已添加并保存 responses_listen（端口可在上方 JSON 改），监听口已随保存启动，现在就能用下面的命令`, `responses_listen added & saved (port editable in the JSON above); the listener started on save — the commands below are ready to use`},
	{`找不到插入位置，请手动在配置 JSON 里加一行 "responses_listen": "127.0.0.1:8081",`, `Insertion point not found; please add a line "responses_listen": "127.0.0.1:8081", to the config JSON manually`},
	{`'（文件不存在，保存将创建）'`, `'(file does not exist; saving will create it)'`},
	{`>加载失败: '+e`, `>Load failed: '+e`},
	{`'⚠ pattern 不允许全字叫 "'`, `'⚠ A pattern must not be exactly "'`},
	{`（gpt-5*）`, ` (gpt-5*)`},
	{`（codex-fable*）`, ` (codex-fable*)`},
	{`>还原配置</option>`, `>Restore config</option>`},
	{`操作: `, `Action: `},
}

// enThinkRepl maps server-pushed thinking values (extractThinkMode) Chinese → English:
// "关"→off, "开 N"→on N. Values reach innerHTML via esc(), so replacement is safe.
var enThinkRepl = map[string]string{
	"[关]": "[off]",
	"[开":  "[on ",
}

// enReplacer is the English page replacer, built once at startup: handlers render pages concurrently,
// so sorting the pair table per request would race on the shared slice; strings.Replacer is immutable
// and safe for concurrent use. Keys are ordered by descending length, so short words (e.g. 「缓存命中」)
// can't pre-emptively truncate long sentences (e.g. 「缓存命中明细（按真实上游模型）」).
var enReplacer = func() *strings.Replacer {
	sorted := append([][2]string(nil), enHTMLRepl...)
	sort.Slice(sorted, func(i, j int) bool { return len(sorted[i][0]) > len(sorted[j][0]) })
	repl := make([]string, 0, len(sorted)*2+len(enThinkRepl)*2)
	for _, p := range sorted {
		repl = append(repl, p[0], p[1])
	}
	for zh, en := range enThinkRepl {
		repl = append(repl, zh, en)
	}
	return strings.NewReplacer(repl...)
}()

// renderLogViewerEN renders the Chinese master page into English;
// unmapped Chinese stays as-is (the browser-side i18n script backstops alert/confirm/prompt).
func renderLogViewerEN(page string) string {
	page = strings.Replace(page, "__DOC_BODY__", logViewerDocEN, 1)
	return enReplacer.Replace(page)
}
