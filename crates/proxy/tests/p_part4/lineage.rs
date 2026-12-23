use crate::common::*;
use crate::support::*;

/// Go `regLineageFlight` (`lineage_test.go:71-78`): registers a flight and runs the same lineage hook
/// the request handler runs.
fn reg_lineage_flight(rec: &RecorderState, id: u64, conv_id: &str, body: &[u8]) -> Arc<Flight> {
    let f = Flight::new(id, SystemTime::now());
    f.set_conv_id(conv_id);
    rec.flights.register(f.clone());
    rec.compute_lineage(&f, body);
    f
}

/// Go `regAnonLineageFlight` (`lineage_test.go:81-87`): the deepseek-harness path — no client session id,
/// content-inferred anonymous session.
fn reg_anon_lineage_flight(rec: &RecorderState, id: u64, body: &[u8]) -> Arc<Flight> {
    let f = Flight::new(id, SystemTime::now());
    rec.flights.register(f.clone());
    rec.compute_anonymous_lineage(&f, body);
    f
}

/// Go `sseWithSignature` (`lineage_test.go:415-417`): an Anthropic SSE chunk carrying one
/// thinking signature_delta.
fn sse_with_signature(sig: &str) -> Vec<u8> {
    format!(
        "event: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"signature_delta\",\"signature\":\"{sig}\"}}}}\n\n"
    )
    .into_bytes()
}

/// Go `archLineageFlight` (`lineage_test.go:420-424`): archives an active flight through the real
/// AddFinished hook (also computing ReplySigs).
fn arch_lineage_flight(rec: &RecorderState, f: &Arc<Flight>) {
    f.set_status(200);
    rec.flights.unregister(f.id);
    rec.add_finished(f);
}

/// Go `TestLineageLinearChain` (`lineage_test.go:89-103`).
#[test]
fn test_lineage_linear_chain() {
    let rig = ProxyRig::new();
    let rec = &rig.app.recorder;
    let f1 = reg_lineage_flight(rec, 1, "s", &anth_lineage_body(&["A"]));
    assert_eq!(f1.last_flight(), 0, "首请求 last={} 应=0", f1.last_flight());
    let f2 = reg_lineage_flight(rec, 2, "s", &anth_lineage_body(&["A", "asst1", "B"]));
    assert_eq!(f2.last_flight(), 1, "#2 last={} 应=1", f2.last_flight());
    let f3 = reg_lineage_flight(
        rec,
        3,
        "s",
        &anth_lineage_body(&["A", "asst1", "B", "asst2", "C"]),
    );
    assert_eq!(f3.last_flight(), 2, "#3 last={} 应=2", f3.last_flight());
}

/// Go `TestLineageSubagentBranchSameSession` (`lineage_test.go:105-122`).
#[test]
fn test_lineage_subagent_branch_same_session() {
    // Sub-agents inherit the session id but run disjoint content: the root links nowhere, its rounds link
    // within the sub-chain, and the main chain resumes across the gap — a tree, not one sticky line.
    let rig = ProxyRig::new();
    let rec = &rig.app.recorder;
    reg_lineage_flight(rec, 1, "s", &anth_lineage_body(&["A"])); // main #1
    let f2 = reg_lineage_flight(rec, 2, "s", &anth_lineage_body(&["P"])); // sub-agent root: disjoint first message
    assert_eq!(
        f2.last_flight(),
        0,
        "子代理根 last={} 应=0",
        f2.last_flight()
    );
    let f3 = reg_lineage_flight(rec, 3, "s", &anth_lineage_body(&["P", "sub1"])); // sub-agent round 2
    assert_eq!(
        f3.last_flight(),
        2,
        "子链 #3 last={} 应=2",
        f3.last_flight()
    );
    let f4 = reg_lineage_flight(rec, 4, "s", &anth_lineage_body(&["A", "asst1", "B"])); // main chain resumes across the gap
    assert_eq!(
        f4.last_flight(),
        1,
        "主链 #4 last={} 应=1",
        f4.last_flight()
    );
}

/// Go `TestLineageRetryIdenticalBody` (`lineage_test.go:124-135`).
#[test]
fn test_lineage_retry_identical_body() {
    let rig = ProxyRig::new();
    let rec = &rig.app.recorder;
    reg_lineage_flight(rec, 1, "s", &anth_lineage_body(&["A", "B"]));
    let f2 = reg_lineage_flight(rec, 2, "s", &anth_lineage_body(&["A", "B"])); // client re-sent the identical body
    assert_eq!(
        f2.last_flight(),
        1,
        "重试 #2 last={} 应=1",
        f2.last_flight()
    );
    let f3 = reg_lineage_flight(rec, 3, "s", &anth_lineage_body(&["A", "B", "C"])); // #1 and #2 both fully contained: newest wins
    assert_eq!(
        f3.last_flight(),
        2,
        "#3 last={} 应=2（并列取最新）",
        f3.last_flight()
    );
}

/// Go `TestLineageNoSession` (`lineage_test.go:137-144`).
#[test]
fn test_lineage_no_session() {
    let rig = ProxyRig::new();
    let rec = &rig.app.recorder;
    reg_lineage_flight(rec, 1, "", &anth_lineage_body(&["A"]));
    let f2 = reg_lineage_flight(rec, 2, "", &anth_lineage_body(&["A", "B"]));
    assert_eq!(
        f2.last_flight(),
        0,
        "无会话标识不应定父，last={}",
        f2.last_flight()
    );
}

/// Go `TestLineageCrossSessionSameContent` (`lineage_test.go:146-153`).
#[test]
fn test_lineage_cross_session_same_content() {
    let rig = ProxyRig::new();
    let rec = &rig.app.recorder;
    reg_lineage_flight(rec, 1, "s1", &anth_lineage_body(&["A"]));
    let f2 = reg_lineage_flight(rec, 2, "s2", &anth_lineage_body(&["A", "B"])); // same content, another session
    assert_eq!(
        f2.last_flight(),
        0,
        "跨会话同内容不应定父，last={}",
        f2.last_flight()
    );
}

/// Go `TestLineageParentAlreadyFinished` (`lineage_test.go:155-168`).
#[test]
fn test_lineage_parent_already_finished() {
    // The usual case: the parent request completed (and left the active registry) before the child arrives.
    let rig = ProxyRig::new();
    let rec = &rig.app.recorder;
    let f1 = reg_lineage_flight(rec, 1, "s", &anth_lineage_body(&["A"]));
    rec.flights.unregister(1);
    rec.finished.append_row_for_test(FinishedFlight {
        id: 1,
        conv_id: "s".to_string(),
        msg_hashes: f1.msg_hashes(),
        ..Default::default()
    });
    let f2 = reg_lineage_flight(rec, 2, "s", &anth_lineage_body(&["A", "B"]));
    assert_eq!(
        f2.last_flight(),
        1,
        "父流已归档 last={} 应=1",
        f2.last_flight()
    );
}

/// Go `TestLineageResponsesInputArray` (`lineage_test.go:169-177`).
#[test]
fn test_lineage_responses_input_array() {
    let rig = ProxyRig::new();
    let rec = &rig.app.recorder;
    reg_lineage_flight(rec, 1, "conv-1", &resp_lineage_body(&["a"]));
    let f2 = reg_lineage_flight(rec, 2, "conv-1", &resp_lineage_body(&["a", "b", "c"]));
    assert_eq!(
        f2.last_flight(),
        1,
        "Responses input 链 last={} 应=1",
        f2.last_flight()
    );
}

/// Go `TestLineageDegenerateBodies` (`lineage_test.go:178-188`).
#[test]
fn test_lineage_degenerate_bodies() {
    let rig = ProxyRig::new();
    let rec = &rig.app.recorder;
    let f1 = reg_lineage_flight(rec, 1, "s", b"not json");
    assert!(
        f1.msg_hashes().is_empty() && f1.last_flight() == 0,
        "非 JSON 不应产生血缘：hashes={} last={}",
        f1.msg_hashes().len(),
        f1.last_flight()
    );
    let f2 = reg_lineage_flight(rec, 2, "s", br#"{"model":"m"}"#);
    assert!(
        f2.msg_hashes().is_empty() && f2.last_flight() == 0,
        "无 messages/input 不应产生血缘：hashes={} last={}",
        f2.msg_hashes().len(),
        f2.last_flight()
    );
}

/// Go `TestLineageCacheControlMigration` (`lineage_test.go:196-223`).
#[test]
fn test_lineage_cache_control_migration() {
    // Claude Code migrates ephemeral cache breakpoints between turns: the same logical element
    // arrives carrying the marker in one request and bare in the next. Hashing must ignore markers,
    // or every such turn breaks the chain.
    let rig = ProxyRig::new();
    let rec = &rig.app.recorder;
    reg_lineage_flight(
        rec,
        1,
        "s",
        &anth_raw_body(&[
            r#"{"role":"user","content":[{"type":"text","text":"A","cache_control":{"type":"ephemeral"}}]}"#,
        ]),
    );
    let f2 = reg_lineage_flight(
        rec,
        2,
        "s",
        &anth_raw_body(&[
            r#"{"role":"user","content":[{"type":"text","text":"A"}]}"#,
            r#"{"role":"assistant","content":[{"type":"text","text":"a1"}]}"#,
        ]),
    );
    assert_eq!(
        f2.last_flight(),
        1,
        "断点迁移不应断链：#2 last={} 应=1",
        f2.last_flight()
    );
    // Marker in first position and carrying a ttl member — same normalization must apply.
    reg_lineage_flight(
        rec,
        3,
        "s",
        &anth_raw_body(&[
            r#"{"role":"user","content":[{"cache_control":{"type":"ephemeral","ttl":"1h"},"type":"text","text":"B"}]}"#,
        ]),
    );
    let f4 = reg_lineage_flight(
        rec,
        4,
        "s",
        &anth_raw_body(&[
            r#"{"role":"user","content":[{"type":"text","text":"B"}]}"#,
            r#"{"role":"assistant","content":[{"type":"text","text":"b1"}]}"#,
        ]),
    );
    assert_eq!(
        f4.last_flight(),
        3,
        "首键位置/ttl 标记不应断链：#4 last={} 应=3",
        f4.last_flight()
    );
}

/// Go `TestLineageDateStampRollover` (`lineage_test.go:224-266`).
#[test]
fn test_lineage_date_stamp_rollover() {
    let rig = ProxyRig::new();
    let rec = &rig.app.recorder;
    let env = |date: &str| -> String {
        format!(
            r#"{{"role":"user","content":[{{"type":"text","text":"\u003cuser_info\u003e\nOS Version: win32\n\nToday's date: {date}\n\nTerminals folder: C:\\\\x\n\u003c/user_info\u003e"}}]}}"#
        )
    };
    let e1 = env("Monday Dec 21, 2026");
    let f1 = reg_lineage_flight(rec, 1, "s", &anth_raw_body(&[&e1]));
    assert_eq!(f1.last_flight(), 0, "首请求 last={} 应=0", f1.last_flight());
    let e2 = env("Tuesday Dec 22, 2026");
    let f2 = reg_lineage_flight(
        rec,
        2,
        "s",
        &anth_raw_body(&[
            &e2,
            r#"{"role":"assistant","content":"a1"}"#,
            r#"{"role":"user","content":"B"}"#,
        ]),
    );
    assert_eq!(
        f2.last_flight(),
        1,
        "跨午夜日期戳不应断链：#2 last={} 应=1",
        f2.last_flight()
    );
    let e3 = env("Wednesday Dec 23, 2026");
    let f3 = reg_lineage_flight(
        rec,
        3,
        "s",
        &anth_raw_body(&[
            &e3,
            r#"{"role":"assistant","content":"a1"}"#,
            r#"{"role":"user","content":"B"}"#,
            r#"{"role":"assistant","content":"a2"}"#,
            r#"{"role":"user","content":"C"}"#,
        ]),
    );
    assert_eq!(
        f3.last_flight(),
        2,
        "多日续写应逐轮成链：#3 last={} 应=2",
        f3.last_flight()
    );
    // The mask only blanks the stamp value: an otherwise-different preamble element still hashes differently
    // (changing the OS line must not become equal to the env above).
    let f4 = reg_lineage_flight(
        rec,
        4,
        "s",
        &anth_raw_body(&[
            r#"{"role":"user","content":[{"type":"text","text":"\u003cuser_info\u003e\nOS Version: linux\n\nToday's date: Tuesday Dec 22, 2026\n\nTerminals folder: C:\\\\x\n\u003c/user_info\u003e"}]}"#,
        ]),
    );
    assert_eq!(
        f4.last_flight(),
        0,
        "非日期部分的差异不应被抹平：#4 last={} 应=0",
        f4.last_flight()
    );
}

/// Go `TestLineageGitStatusRollover` (`lineage_test.go:267-314`).
#[test]
fn test_lineage_git_status_rollover() {
    let rig = ProxyRig::new();
    let rec = &rig.app.recorder;
    let esc = |status: &str| -> String {
        format!(
            r#"{{"role":"user","content":[{{"type":"text","text":"\u003cuser_info\u003e\nOS Version: win32\n\u003c/user_info\u003e\n\n\u003cgit_status\u003e\n{status}\n\u003c/git_status\u003e\n\n\u003cagent_transcripts\u003e\nstable tail\n\u003c/agent_transcripts\u003e"}}]}}"#
        )
    };
    let raw = |status: &str| -> String {
        format!(
            r#"{{"role":"user","content":[{{"type":"text","text":"<user_info>\nOS Version: win32\n</user_info>\n\n<git_status>\n{status}\n</git_status>\n\n<agent_transcripts>\nstable tail\n</agent_transcripts>"}}]}}"#
        )
    };
    let s1 = esc(r#"## main...origin/main\n?? tmp/"#);
    let f1 = reg_lineage_flight(rec, 1, "s", &anth_raw_body(&[&s1]));
    assert_eq!(f1.last_flight(), 0, "首请求 last={} 应=0", f1.last_flight());
    let s2 = esc("## main...origin/main\\n M internal/logview/page.go\\n?? tmp/");
    let f2 = reg_lineage_flight(
        rec,
        2,
        "s",
        &anth_raw_body(&[
            &s2,
            r#"{"role":"assistant","content":"a1"}"#,
            r#"{"role":"user","content":"B"}"#,
        ]),
    );
    assert_eq!(
        f2.last_flight(),
        1,
        "git_status 快照刷新不应断链（转义标签）：#2 last={} 应=1",
        f2.last_flight()
    );
    let r3 = raw("## main...origin/main\\n M another.go\\n?? tmp/");
    let f3 = reg_lineage_flight(
        rec,
        3,
        "s",
        &anth_raw_body(&[
            &r3,
            r#"{"role":"assistant","content":"a1"}"#,
            r#"{"role":"user","content":"B"}"#,
        ]),
    );
    assert_eq!(
        f3.last_flight(),
        0,
        "裸 <git_status> 形式与转义形式来自不同请求体形态，不应互相链上：#3 last={} 应=0",
        f3.last_flight()
    );
    let f4 = reg_lineage_flight(
        rec,
        4,
        "s",
        &anth_raw_body(&[
            &r3,
            r#"{"role":"assistant","content":"a1"}"#,
            r#"{"role":"user","content":"B"}"#,
            r#"{"role":"assistant","content":"a2"}"#,
            r#"{"role":"user","content":"C"}"#,
        ]),
    );
    assert_eq!(
        f4.last_flight(),
        3,
        "裸标签形态的续轮应链向 #3：#4 last={} 应=3",
        f4.last_flight()
    );
    let f5 = reg_lineage_flight(
        rec,
        5,
        "s",
        &anth_raw_body(&[
            r#"{"role":"user","content":[{"type":"text","text":"\u003cuser_info\u003e\nOS Version: linux\n\u003c/user_info\u003e\n\n\u003cgit_status\u003e\nidentical\n\u003c/git_status\u003e\n\n\u003cagent_transcripts\u003e\nstable tail\n\u003c/agent_transcripts\u003e"}]}"#,
            r#"{"role":"assistant","content":"a1"}"#,
            r#"{"role":"user","content":"B"}"#,
        ]),
    );
    assert_eq!(
        f5.last_flight(),
        0,
        "快照块之外的差异不应被抹平：#5 last={} 应=0",
        f5.last_flight()
    );
}

/// Go `TestLineageTailElementGrowth` (`lineage_test.go:315-333`).
#[test]
fn test_lineage_tail_element_growth() {
    // Between turns the client grows the LAST message's content array interiorly (new blocks land
    // before a trailing block, so the grown element is not even a byte prefix extension). The grown
    // parent must outrank a shorter fully-contained ancestor via the tail element's common byte prefix.
    let rig = ProxyRig::new();
    let rec = &rig.app.recorder;
    reg_lineage_flight(
        rec,
        1,
        "s",
        &anth_raw_body(&[r#"{"role":"user","content":[{"type":"text","text":"root"}]}"#]),
    );
    reg_lineage_flight(
        rec,
        2,
        "s",
        &anth_raw_body(&[
            r#"{"role":"user","content":[{"type":"text","text":"root"}]}"#,
            r#"{"role":"user","content":[{"type":"text","text":"X"},{"type":"text","text":"TAILBLOCK"}]}"#,
        ]),
    );
    let f3 = reg_lineage_flight(
        rec,
        3,
        "s",
        &anth_raw_body(&[
            r#"{"role":"user","content":[{"type":"text","text":"root"}]}"#,
            r#"{"role":"user","content":[{"type":"text","text":"X"},{"type":"text","text":"NEWBLOCK"},{"type":"text","text":"TAILBLOCK"}]}"#,
        ]),
    );
    assert_eq!(
        f3.last_flight(),
        2,
        "尾元素内部生长应链向生长父：#3 last={} 应=2",
        f3.last_flight()
    );
}

/// Go `TestLineageRewindPrefersContainedAncestor` (`lineage_test.go:334-345`).
#[test]
fn test_lineage_rewind_prefers_contained_ancestor() {
    // Rewind (fork off an earlier point): the child shares a 2-element prefix with both the branch
    // tip [A,B,C,D] and the forked-from state [A,B]; equal scores must prefer the fully contained one.
    let rig = ProxyRig::new();
    let rec = &rig.app.recorder;
    reg_lineage_flight(rec, 1, "s", &anth_lineage_body(&["A", "B", "C", "D"]));
    reg_lineage_flight(rec, 2, "s", &anth_lineage_body(&["A", "B"]));
    let f3 = reg_lineage_flight(rec, 3, "s", &anth_lineage_body(&["A", "B", "X"]));
    assert_eq!(
        f3.last_flight(),
        2,
        "回溯分叉应链向被完整包含的祖先：#3 last={} 应=2",
        f3.last_flight()
    );
}

/// Go `TestLineageShapePrefixNotEnough` (`lineage_test.go:346-356`).
#[test]
fn test_lineage_shape_prefix_not_enough() {
    // Two unrelated same-session openings share the JSON shape's leading bytes but no whole element:
    // zero full elements must never link, no matter how long the tail byte prefix looks.
    let rig = ProxyRig::new();
    let rec = &rig.app.recorder;
    reg_lineage_flight(rec, 1, "s", &anth_lineage_body(&["A"]));
    let f2 = reg_lineage_flight(rec, 2, "s", &anth_lineage_body(&["B"]));
    assert_eq!(
        f2.last_flight(),
        0,
        "仅有 JSON 外壳字节相同不应定父：#2 last={} 应=0",
        f2.last_flight()
    );
}

/// Go `TestAnonymousLineageChain` (`lineage_test.go:357-380`).
#[test]
fn test_anonymous_lineage_chain() {
    // deepseek-harness's pi-ai lane sends no session id: the first request mints an anonymous session id and
    // later prefix-sharing turns inherit it, so both the 「#N<-M」 tag and the cache-age anchor work.
    let rig = ProxyRig::new();
    let rec = &rig.app.recorder;
    let f1 = reg_anon_lineage_flight(rec, 1, &anth_lineage_body(&["A"]));
    assert_eq!(
        f1.last_flight(),
        0,
        "匿名首请求 last={} 应=0",
        f1.last_flight()
    );
    assert!(
        f1.conv_id().starts_with("anon:"),
        "匿名首请求应铸出 anon: id，实际 {:?}",
        f1.conv_id()
    );
    let f2 = reg_anon_lineage_flight(rec, 2, &anth_lineage_body(&["A", "asst1", "B"]));
    assert!(
        f2.last_flight() == 1 && f2.conv_id() == f1.conv_id(),
        "匿名第 2 轮应继承首轮 id：last={} conv={:?}，want 1/{:?}",
        f2.last_flight(),
        f2.conv_id(),
        f1.conv_id()
    );
    assert_eq!(
        f2.conv_key(),
        format!("{}|", f1.conv_id()),
        "匿名会话的缓存年龄锚键 = {:?}，want {:?}",
        f2.conv_key(),
        format!("{}|", f1.conv_id())
    );
    let f3 = reg_anon_lineage_flight(
        rec,
        3,
        &anth_lineage_body(&["A", "asst1", "B", "asst2", "C"]),
    );
    assert!(
        f3.last_flight() == 2 && f3.conv_id() == f1.conv_id(),
        "匿名第 3 轮应链向第 2 轮：last={} conv={:?}，want 2/{:?}",
        f3.last_flight(),
        f3.conv_id(),
        f1.conv_id()
    );
}

/// Go `TestAnonymousLineageSeparateConversations` (`lineage_test.go:381-397`).
#[test]
fn test_anonymous_lineage_separate_conversations() {
    let rig = ProxyRig::new();
    let rec = &rig.app.recorder;
    let a1 = reg_anon_lineage_flight(rec, 1, &anth_lineage_body(&["A"]));
    let b1 = reg_anon_lineage_flight(rec, 2, &anth_lineage_body(&["P"])); // unrelated opening: its own anonymous session
    assert!(
        b1.last_flight() == 0 && b1.conv_id() != a1.conv_id(),
        "无关开头应另起匿名会话：last={} conv={:?}（a={:?}）",
        b1.last_flight(),
        b1.conv_id(),
        a1.conv_id()
    );
    let b2 = reg_anon_lineage_flight(rec, 3, &anth_lineage_body(&["P", "sub1"]));
    assert!(
        b2.last_flight() == 2 && b2.conv_id() == b1.conv_id(),
        "B 会话续轮应链向 B 首轮：last={} conv={:?}，want 2/{:?}",
        b2.last_flight(),
        b2.conv_id(),
        b1.conv_id()
    );
    let a2 = reg_anon_lineage_flight(rec, 4, &anth_lineage_body(&["A", "asst1", "B"]));
    assert!(
        a2.last_flight() == 1 && a2.conv_id() == a1.conv_id(),
        "A 会话续轮应链回 A 首轮（跨过 B）：last={} conv={:?}，want 1/{:?}",
        a2.last_flight(),
        a2.conv_id(),
        a1.conv_id()
    );
}

/// Go `TestAnonymousLineageIgnoresExplicitSessions` (`lineage_test.go:398-412`).
#[test]
fn test_anonymous_lineage_ignores_explicit_sessions() {
    // A request carrying a real client session id must never be picked as the parent of an anonymous one,
    // and the anonymous fallback must not disturb the explicit-id partition.
    let rig = ProxyRig::new();
    let rec = &rig.app.recorder;
    reg_lineage_flight(rec, 1, "claude-sess", &anth_lineage_body(&["A"]));
    let f2 = reg_anon_lineage_flight(rec, 2, &anth_lineage_body(&["A", "B"]));
    assert_eq!(
        f2.last_flight(),
        0,
        "匿名请求不应链向带显式会话 id 的流：last={} 应=0",
        f2.last_flight()
    );
    // Reverse direction: an explicit-session request must not link to an anonymous flight either.
    let f3 = reg_lineage_flight(rec, 3, "other-sess", &anth_lineage_body(&["A", "B"]));
    assert_eq!(
        f3.last_flight(),
        0,
        "显式会话请求不应链向匿名流：last={} 应=0",
        f3.last_flight()
    );
}

/// Go `TestAnonymousLineageIdenticalOpeningsSeparate` (`lineage_test.go:426-458`).
#[test]
fn test_anonymous_lineage_identical_openings_separate() {
    // Two new conversations opening with the very same message: the second must start its own anonymous
    // session (not link to the first), and their follow-ups must chain to their own opening by matching the
    // assistant thinking signature replayed after the shared prefix.
    let rig = ProxyRig::new();
    let rec = &rig.app.recorder;
    let hello = anth_lineage_body(&["hello"]);
    let f1 = reg_anon_lineage_flight(rec, 1, &hello);
    let f2 = reg_anon_lineage_flight(rec, 2, &hello);
    assert!(
        f2.last_flight() == 0 && f2.conv_id() != f1.conv_id(),
        "同开头的新会话应另起匿名会话：last={} conv={:?}（首会话={:?}）",
        f2.last_flight(),
        f2.conv_id(),
        f1.conv_id()
    );
    f1.append_content(&sse_with_signature("sig-A"));
    f2.append_content(&sse_with_signature("sig-B"));
    arch_lineage_flight(rec, &f1);
    arch_lineage_flight(rec, &f2);

    let follow_body = |sig: &str, next: &str| -> Vec<u8> {
        let asst = format!(
            r#"{{"role":"assistant","content":[{{"type":"thinking","thinking":"t","signature":"{sig}"}},{{"type":"text","text":"reply"}}]}}"#
        );
        let usr = format!(r#"{{"role":"user","content":"{next}"}}"#);
        anth_raw_body(&[r#"{"role":"user","content":"hello"}"#, &asst, &usr])
    };
    let f3 = reg_anon_lineage_flight(rec, 3, &follow_body("sig-A", "A2"));
    assert!(
        f3.last_flight() == 1 && f3.conv_id() == f1.conv_id(),
        "A 的续轮应链向 A 首轮：last={} conv={:?}，want 1/{:?}",
        f3.last_flight(),
        f3.conv_id(),
        f1.conv_id()
    );
    let f4 = reg_anon_lineage_flight(rec, 4, &follow_body("sig-B", "B2"));
    assert!(
        f4.last_flight() == 2 && f4.conv_id() == f2.conv_id(),
        "B 的续轮应链向 B 首轮：last={} conv={:?}，want 2/{:?}",
        f4.last_flight(),
        f4.conv_id(),
        f2.conv_id()
    );
}

/// Go `TestAnonymousLineageStrictExtension` (`lineage_test.go:459-500`).
#[test]
fn test_anonymous_lineage_strict_extension() {
    // A new conversation that merely shares an opening (or opening preamble) with an older, longer
    // conversation is shorter / diverges before that conversation's end: it must not attach to it.
    let rig = ProxyRig::new();
    let rec = &rig.app.recorder;
    let old = reg_anon_lineage_flight(
        rec,
        1,
        &anth_raw_body(&[
            r#"{"role":"user","content":"hello"}"#,
            r#"{"role":"user","content":"<system-reminder>time T1</system-reminder>"}"#,
            r#"{"role":"assistant","content":"reply"}"#,
        ]),
    );
    assert_ne!(old.conv_id(), "", "旧会话应有匿名 id");
    // Shorter opening sharing element 0 with a longer candidate: not an extension.
    let f2 = reg_anon_lineage_flight(
        rec,
        2,
        &anth_raw_body(&[
            r#"{"role":"user","content":"hello"}"#,
            r#"{"role":"user","content":"<system-reminder>time T2</system-reminder>"}"#,
        ]),
    );
    assert!(
        f2.last_flight() == 0 && f2.conv_id() != old.conv_id(),
        "仅共享开头的新会话不应链向旧会话：last={} conv={:?}",
        f2.last_flight(),
        f2.conv_id()
    );
    // Longer body that shares a two-element prefix but diverges at the candidate's last element: not an extension.
    let f3 = reg_anon_lineage_flight(
        rec,
        3,
        &anth_raw_body(&[
            r#"{"role":"user","content":"hello"}"#,
            r#"{"role":"user","content":"<system-reminder>time T1</system-reminder>"}"#,
            r#"{"role":"assistant","content":"other"}"#,
            r#"{"role":"user","content":"more"}"#,
        ]),
    );
    assert!(
        f3.last_flight() == 0 && f3.conv_id() != old.conv_id() && f3.conv_id() != f2.conv_id(),
        "分叉的不同会话不应链向旧会话：last={} conv={:?}",
        f3.last_flight(),
        f3.conv_id()
    );
    // Proper continuation (old's full chain is a strict prefix): links.
    let f4 = reg_anon_lineage_flight(
        rec,
        4,
        &anth_raw_body(&[
            r#"{"role":"user","content":"hello"}"#,
            r#"{"role":"user","content":"<system-reminder>time T1</system-reminder>"}"#,
            r#"{"role":"assistant","content":"reply"}"#,
            r#"{"role":"user","content":"next"}"#,
        ]),
    );
    assert!(
        f4.last_flight() == 1 && f4.conv_id() == old.conv_id(),
        "严格前缀延续应链向旧会话：last={} conv={:?}，want 1/{:?}",
        f4.last_flight(),
        f4.conv_id(),
        old.conv_id()
    );
}

/// Go `TestAnonymousLineageRetrySameBodyNewRoot` (`lineage_test.go:501-512`).
#[test]
fn test_anonymous_lineage_retry_same_body_new_root() {
    // An identical body is never treated as a child (it could be another new conversation); both flights
    // keep separate anonymous sessions.
    let rig = ProxyRig::new();
    let rec = &rig.app.recorder;
    let body = anth_lineage_body(&["same"]);
    let f1 = reg_anon_lineage_flight(rec, 1, &body);
    let f2 = reg_anon_lineage_flight(rec, 2, &body);
    assert!(
        f1.last_flight() == 0 && f2.last_flight() == 0 && f1.conv_id() != f2.conv_id(),
        "相同 body 不应互链：last={}/{} conv={:?}/{:?}",
        f1.last_flight(),
        f2.last_flight(),
        f1.conv_id(),
        f2.conv_id()
    );
}

/// Go `TestDeepSeekHarnessUADetection` (`lineage_test.go:513-530`).
#[test]
fn test_deepseek_harness_ua_detection() {
    let yes = [
        "deepseek-harness/0.2.3 (+https://github.com/deepseek-ai/deepseek-harness)",
        "deepseek-harness/0.2.3-rc.4 (+https://github.com/deepseek-ai/deepseek-harness) dsh-profile/web",
        "DEEPSEEK-HARNESS/1.0",
    ];
    let no = [
        "",
        "claude-cli/2.0.0 (external, cli)",
        "pi/1.0 (win32; node/v22; x64)",
        "curl/8.0",
    ];
    for ua in yes {
        assert!(
            test_internals::is_deepseek_harness_ua(ua),
            "isDeepSeekHarnessUA({ua:?}) = false, want true"
        );
    }
    for ua in no {
        assert!(
            !test_internals::is_deepseek_harness_ua(ua),
            "isDeepSeekHarnessUA({ua:?}) = true, want false"
        );
    }
}

#[derive(Debug, Clone, Default)]
struct LineageRow {
    id: u64,
    last: u64,
    cache_age: String,
    cache_read: i64,
    cache_creation: i64,
}

async fn post_lineage_msg(proxy: &RunningServer, body: &str, ua: &str) {
    let mut headers: Vec<(&str, &str)> = vec![("Content-Type", "application/json")];
    if !ua.is_empty() {
        headers.push(("User-Agent", ua));
    }
    let _resp = http_client_call(
        "POST",
        &proxy.endpoint("/v1/messages"),
        &headers,
        body.as_bytes(),
    )
    .await;
}

async fn read_lineage_rows(console: &RunningServer) -> Vec<LineageRow> {
    let resp = http_client_call("GET", &console.endpoint("/__recentflights"), &[], &[]).await;
    assert_eq!(
        resp.status, 200,
        "GET /__recentflights: status {}",
        resp.status
    );
    let d: Value = serde_json::from_slice(&resp.body)
        .unwrap_or_else(|e| panic!("decode /__recentflights: {e}"));
    let mut out = Vec::new();
    if let Some(list) = d.get("list").and_then(|l| l.as_array()) {
        for r in list {
            out.push(LineageRow {
                id: r.get("id").and_then(|x| x.as_u64()).unwrap_or(0),
                last: r.get("last").and_then(|x| x.as_u64()).unwrap_or(0),
                cache_age: r
                    .get("cacheAge")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string(),
                cache_read: json_to_int64(r.get("cacheRead")),
                cache_creation: json_to_int64(r.get("cacheCreation")),
            });
        }
    }
    out
}

async fn wait_lineage_row<F>(console: &RunningServer, id: u64, ok: F) -> LineageRow
where
    F: Fn(&LineageRow) -> bool,
{
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let rows = read_lineage_rows(console).await;
        for r in &rows {
            if r.id == id {
                if ok(r) {
                    return r.clone();
                }
                break;
            }
        }
        if Instant::now() > deadline {
            panic!(
                "stream #{id} did not archive with the expected lineage/cacheAge; recent={rows:?}"
            );
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Go `TestAnonymousLineageEndToEnd` (`lineage_test.go:535-643`).
#[tokio::test]
async fn test_anonymous_lineage_end_to_end() {
    let upstream = spawn_sync_upstream(|_req| MockResp::sse(COMPACTION_UPSTREAM_SSE)).await;
    let rig = ProxyRig::new_with_cfg(Config {
        upstream: upstream.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        ..Default::default()
    });
    reset_stats(&rig.app);

    let proxy = serve_handler(&rig.app).await;
    let console = compaction_console_server(&rig.app).await;

    const DSH_UA: &str =
        "deepseek-harness/0.2.3 (+https://github.com/deepseek-ai/deepseek-harness)";
    post_lineage_msg(
        &proxy,
        r#"{"model":"deepseek-flash","stream":true,"messages":[{"role":"user","content":"A"}]}"#,
        DSH_UA,
    )
    .await;
    post_lineage_msg(
        &proxy,
        r#"{"model":"deepseek-flash","stream":true,"messages":[{"role":"user","content":"A"},{"role":"assistant","content":"a1"},{"role":"user","content":"B"}]}"#,
        DSH_UA,
    )
    .await;

    let r1 = wait_lineage_row(&console, 1, |r| r.id == 1).await;
    assert_eq!(r1.last, 0, "DSH 首轮 last={} 应=0", r1.last);
    let r2 = wait_lineage_row(&console, 2, |r| r.id == 2 && r.cache_age != "-").await;
    assert_eq!(r2.last, 1, "DSH 第 2 轮 last={} 应=1（#2<-1）", r2.last);
    assert!(
        r2.cache_age.contains(':'),
        "DSH 第 2 轮 cacheAge = {:?}，应为计时的 m:ss",
        r2.cache_age
    );

    post_lineage_msg(
        &proxy,
        r#"{"model":"deepseek-flash","stream":true,"messages":[{"role":"user","content":"C"}]}"#,
        "",
    )
    .await;
    post_lineage_msg(
        &proxy,
        r#"{"model":"deepseek-flash","stream":true,"messages":[{"role":"user","content":"C"},{"role":"assistant","content":"c1"},{"role":"user","content":"D"}]}"#,
        "",
    )
    .await;
    let r3 = wait_lineage_row(&console, 3, |r| r.id == 3).await;
    let r4 = wait_lineage_row(&console, 4, |r| r.id == 4).await;
    assert!(
        r3.last == 0 && r4.last == 0,
        "非 DSH 无会话标识仍不应定父：last={}/{}",
        r3.last,
        r4.last
    );
    assert!(
        r3.cache_age != "-"
            && !r3.cache_age.starts_with('[')
            && r4.cache_age != "-"
            && !r4.cache_age.starts_with('['),
        "非 DSH 无会话标识完成行应各自显示递增值缓存年龄（不互冻方括号、不显示 -）：{:?}/{:?}",
        r3.cache_age,
        r4.cache_age
    );
}
