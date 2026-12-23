//! Conversation lineage hashing and parent resolution (`internal/recorder/lineage.go`).

use std::collections::HashSet;
use std::sync::Arc;

use crate::flight::{FinishedStore, Flight, FlightRegistry};
use crate::gojson::{
    array_elements, contains_subslice, dec_raw, dec_string, index_subslice, key_is, struct_members,
    trim_go_space,
};

pub const LINEAGE_HASH_CAP: usize = 4096;
pub const LINEAGE_TAIL_CAP: usize = 32 << 10;
pub const ANON_CONV_PREFIX: &str = "anon:";

fn fnv1a64(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Simulates Go's `b = append(b[:start], b[end:]...)` on a caller-owned slice header of
/// length `buf.len()`: shifts bytes left in the SAME backing buffer, returns the new logical
/// length `n` without changing `buf.len()`. Callers using the returned slice read `&buf[..n]`;
/// callers reusing the original variable (`bb` in Go's golden test) read `&buf[..]` with its
/// stale shifted tail, reproducing Go's exact shared-backing-array semantics.
pub(crate) fn strip_cache_control_inplace_sim(buf: &mut Vec<u8>) -> usize {
    const KEY: &[u8] = b"\"cache_control\"";
    let mut n = buf.len();
    let mut i = 0usize;
    while i < n {
        let Some(rel_j) = index_subslice(&buf[i..n], KEY, 0) else {
            break;
        };
        let start0 = i + rel_j;
        let mut start = start0;
        let mut m = start0 + KEY.len();
        while m < n && matches!(buf[m], b' ' | b'\t' | b'\r' | b'\n') {
            m += 1;
        }
        if m >= n || buf[m] != b':' {
            i = start + KEY.len();
            continue;
        }
        m += 1;
        while m < n && matches!(buf[m], b' ' | b'\t' | b'\r' | b'\n') {
            m += 1;
        }
        if m >= n || buf[m] != b'{' {
            i = start + KEY.len();
            continue;
        }
        let mut depth: i32 = 0;
        let mut in_str = false;
        let mut esc = false;
        let mut end: isize = -1;
        for (p, &c) in buf.iter().enumerate().take(n).skip(m) {
            if in_str {
                if esc {
                    esc = false;
                } else if c == b'\\' {
                    esc = true;
                } else if c == b'"' {
                    in_str = false;
                }
                continue;
            }
            match c {
                b'"' => in_str = true,
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = p as isize + 1;
                    }
                }
                _ => {}
            }
            if end >= 0 {
                break;
            }
        }
        if end < 0 {
            break;
        }
        let mut end = end as usize;
        if start > 0 && buf[start - 1] == b',' {
            start -= 1;
        } else if end < n && buf[end] == b',' {
            end += 1;
        }
        buf.copy_within(end..n, start);
        n -= end - start;
        i = start;
    }
    n
}

/// `stripCacheControl` (`lineage.go:28`): pure convenience returning the normalized bytes.
pub(crate) fn strip_cache_control(b: &[u8]) -> Vec<u8> {
    let mut buf = b.to_vec();
    let n = strip_cache_control_inplace_sim(&mut buf);
    buf.truncate(n);
    buf
}

pub(crate) fn strip_git_status_body(b: &[u8]) -> Vec<u8> {
    const MARKS: [(&[u8], &[u8]); 2] = [
        (br"\u003cgit_status\u003e", br"\u003c/git_status\u003e"),
        (b"<git_status>", b"</git_status>"),
    ];
    let mut out: Vec<u8> = Vec::new();
    let mut i = 0usize;
    while i < b.len() {
        let mut open_idx: Option<usize> = None;
        let mut open_len = 0usize;
        let mut close_mark: &[u8] = &[];
        for (om, cm) in &MARKS {
            if let Some(p) = index_subslice(b, om, i) {
                if open_idx.map_or(true, |oi| p < oi) {
                    open_idx = Some(p);
                    open_len = om.len();
                    close_mark = cm;
                }
            }
        }
        let Some(open_pos) = open_idx else {
            out.extend_from_slice(&b[i..]);
            break;
        };
        let body_start = open_pos + open_len;
        let Some(rel) = index_subslice(&b[body_start..], close_mark, 0) else {
            out.extend_from_slice(&b[i..]);
            break;
        };
        out.extend_from_slice(&b[i..body_start]);
        i = body_start + rel;
    }
    out
}

pub(crate) fn strip_date_stamp_value(b: &[u8]) -> Vec<u8> {
    const KEY: &[u8] = b"Today's date:";
    if !contains_subslice(b, KEY) {
        return b.to_vec();
    }
    let mut out: Vec<u8> = Vec::new();
    let mut i = 0usize;
    while i < b.len() {
        let Some(rel) = index_subslice(&b[i..], KEY, 0) else {
            out.extend_from_slice(&b[i..]);
            break;
        };
        let start = i + rel;
        out.extend_from_slice(&b[i..start + KEY.len()]);
        let mut p = start + KEY.len();
        while p < b.len() && (b[p] == b' ' || b[p] == b'\t') {
            p += 1;
        }
        while p < b.len() && !matches!(b[p], b'"' | b'\\' | b'\n' | b'\r') {
            p += 1;
        }
        i = p;
    }
    out
}

pub(crate) fn strip_volatile_env_blocks(b: &[u8]) -> Vec<u8> {
    if !contains_subslice(b, b"git_status") && !contains_subslice(b, b"Today's date:") {
        return b.to_vec();
    }
    strip_date_stamp_value(&strip_git_status_body(b))
}

/// `hashLineage` (`lineage.go:182`): returns `(normalized_elements, hashes)`, both empty
/// when `LocateTopFields` fails, no `messages`/`input` array key is found (first such key in
/// appearance order wins, even if empty/invalid), or the array fails to decode / is empty.
pub(crate) fn hash_lineage(body: &[u8]) -> (Vec<Vec<u8>>, Vec<u64>) {
    let Some(spans) = p429_jsonutil::locate_top_fields(body) else {
        return (Vec::new(), Vec::new());
    };
    for s in spans {
        if s.name != "messages" && s.name != "input" {
            continue;
        }
        let val = &body[s.val_start..s.val_end];
        let Some(raw) = array_elements(val) else {
            return (Vec::new(), Vec::new());
        };
        if raw.is_empty() {
            return (Vec::new(), Vec::new());
        }
        let n = raw.len().min(LINEAGE_HASH_CAP);
        let mut elems = Vec::with_capacity(n);
        let mut hashes = Vec::with_capacity(n);
        for e in raw.into_iter().take(LINEAGE_HASH_CAP) {
            let norm = strip_volatile_env_blocks(&strip_cache_control(e));
            let h = fnv1a64(&norm);
            elems.push(norm);
            hashes.push(h);
        }
        return (elems, hashes);
    }
    (Vec::new(), Vec::new())
}

pub(crate) fn common_prefix_len(a: &[u8], b: &[u8]) -> usize {
    let n = a.len().min(b.len());
    let mut i = 0usize;
    while i < n && a[i] == b[i] {
        i += 1;
    }
    i
}

struct SigHolder {
    signature: String,
}

impl Default for SigHolder {
    fn default() -> Self {
        Self {
            signature: String::new(),
        }
    }
}

/// `extractReplySignatures` (`lineage.go:235`): non-empty thinking signatures from
/// `data:` lines containing `"signature"`, `delta` first then `content_block` per line,
/// deduplicated in first-seen order.
pub(crate) fn extract_reply_signatures(content: &[u8]) -> Vec<String> {
    if content.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut add = |sig: &str| {
        if !sig.is_empty() && !seen.contains(sig) {
            seen.insert(sig.to_string());
            out.push(sig.to_string());
        }
    };
    for line in content.split(|&c| c == b'\n') {
        let l = trim_go_space(line);
        if !l.starts_with(b"data:") {
            continue;
        }
        let payload = trim_go_space(&l[5..]);
        if !contains_subslice(payload, b"\"signature\"") {
            continue;
        }
        let Some((is_null, members)) = struct_members(payload) else {
            continue;
        };
        let mut err = false;
        let mut delta: Option<SigHolder> = None;
        let mut content_block: Option<SigHolder> = None;
        if !is_null {
            for (k, v) in members {
                if key_is(&k, "delta") {
                    match struct_members(v) {
                        None => err = true,
                        Some((dnull, ms)) => {
                            if dnull {
                                delta = None;
                            } else {
                                let d = delta.get_or_insert_with(SigHolder::default);
                                for (dk, dv) in ms {
                                    if key_is(&dk, "signature") {
                                        dec_string(&mut d.signature, dv, &mut err);
                                    }
                                }
                            }
                        }
                    }
                } else if key_is(&k, "content_block") {
                    match struct_members(v) {
                        None => err = true,
                        Some((cnull, ms)) => {
                            if cnull {
                                content_block = None;
                            } else {
                                let cb = content_block.get_or_insert_with(SigHolder::default);
                                for (dk, dv) in ms {
                                    if key_is(&dk, "signature") {
                                        dec_string(&mut cb.signature, dv, &mut err);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if err {
            continue;
        }
        if let Some(d) = delta {
            add(&d.signature);
        }
        if let Some(cb) = content_block {
            add(&cb.signature);
        }
    }
    out
}

pub(crate) fn assistant_element_signatures(elem: &[u8]) -> Vec<String> {
    let Some((is_null, members)) = struct_members(elem) else {
        return Vec::new();
    };
    if is_null {
        return Vec::new();
    }
    let mut role = String::new();
    let mut content_raw: Option<Vec<u8>> = None;
    let mut err = false;
    for (k, v) in members {
        if key_is(&k, "role") {
            dec_string(&mut role, v, &mut err);
        } else if key_is(&k, "content") {
            dec_raw(&mut content_raw, v);
        }
    }
    if err || role != "assistant" {
        return Vec::new();
    }
    let Some(raw) = content_raw else {
        return Vec::new();
    };
    let Some(blocks) = array_elements(&raw) else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    for e in blocks {
        let Some((bnull, ms)) = struct_members(e) else {
            return Vec::new();
        };
        let mut sig = String::new();
        if !bnull {
            for (k, v) in ms {
                if key_is(&k, "signature") {
                    dec_string(&mut sig, v, &mut err);
                }
            }
        }
        if err {
            return Vec::new();
        }
        if !sig.is_empty() {
            out.push(sig);
        }
    }
    out
}

fn find_lineage_match<F: Fn(&str, u64) -> bool>(
    store: &FinishedStore,
    flights: &FlightRegistry,
    id: u64,
    elems: &[Vec<u8>],
    hashes: &[u64],
    accept: F,
) -> (u64, String) {
    let active_handles = flights.snapshot();
    let mut active_rows: Vec<(String, u64, Vec<u64>, Vec<u8>)> =
        Vec::with_capacity(active_handles.len());
    for f in &active_handles {
        let (cid, mh, mt) =
            f.with_inner(|i| (i.conv_id.clone(), i.msg_hashes.clone(), i.msg_tail.clone()));
        active_rows.push((cid, f.id, mh, mt));
    }
    drop(active_handles);
    let finished_rows = store.lineage_candidates_snapshot();

    let mut best: u64 = 0;
    let mut best_conv = String::new();
    let mut best_full = 0usize;
    let mut best_tail = 0usize;
    let mut best_contained = false;

    let mut consider = |cid: &str, fid: u64, cand: &[u64], cand_tail: &[u8]| {
        if fid >= id || cand.is_empty() || !accept(cid, fid) {
            return;
        }
        let mut full = 0usize;
        let limit = cand.len().min(hashes.len());
        while full < limit && cand[full] == hashes[full] {
            full += 1;
        }
        if full < 1 {
            return;
        }
        let contained = full == cand.len();
        let mut tail = 0usize;
        if !contained && full == cand.len() - 1 && full < elems.len() && !cand_tail.is_empty() {
            tail = common_prefix_len(cand_tail, &elems[full]);
        }
        if full > best_full
            || (full == best_full && tail > best_tail)
            || (full == best_full && tail == best_tail && contained && !best_contained)
            || (full == best_full && tail == best_tail && contained == best_contained && fid > best)
        {
            best = fid;
            best_conv = cid.to_string();
            best_full = full;
            best_tail = tail;
            best_contained = contained;
        }
    };

    for (cid, fid, mh, mt) in &active_rows {
        consider(cid, *fid, mh, mt);
    }
    for r in &finished_rows {
        consider(&r.conv_id, r.id, &r.msg_hashes, &r.msg_tail);
    }
    (best, best_conv)
}

fn find_lineage_parent(
    store: &FinishedStore,
    flights: &FlightRegistry,
    conv_id: &str,
    id: u64,
    elems: &[Vec<u8>],
    hashes: &[u64],
) -> u64 {
    find_lineage_match(store, flights, id, elems, hashes, |cid, _| cid == conv_id).0
}

struct AnonCand {
    fid: u64,
    cid: String,
    sigs: Vec<String>,
    active: Option<Arc<Flight>>,
}

fn find_anonymous_parent(
    store: &FinishedStore,
    flights: &FlightRegistry,
    id: u64,
    elems: &[Vec<u8>],
    hashes: &[u64],
) -> (u64, String) {
    let mut best_len = 0usize;
    let mut ties: Vec<AnonCand> = Vec::new();

    let mut consider =
        |cid: &str, fid: u64, cand: &[u64], sigs: Vec<String>, active: Option<Arc<Flight>>| {
            if !cid.starts_with(ANON_CONV_PREFIX)
                || fid >= id
                || cand.is_empty()
                || cand.len() >= hashes.len()
            {
                return;
            }
            if cand != &hashes[..cand.len()] {
                return;
            }
            if cand.len() > best_len {
                best_len = cand.len();
                ties.clear();
            }
            if cand.len() == best_len {
                ties.push(AnonCand {
                    fid,
                    cid: cid.to_string(),
                    sigs,
                    active,
                });
            }
        };

    let active_handles = flights.snapshot();
    for f in &active_handles {
        let (cid, mh) = f.with_inner(|i| (i.conv_id.clone(), i.msg_hashes.clone()));
        consider(&cid, f.id, &mh, Vec::new(), Some(f.clone()));
    }
    drop(active_handles);
    let finished_rows = store.lineage_candidates_snapshot();
    for r in &finished_rows {
        consider(&r.conv_id, r.id, &r.msg_hashes, r.reply_sigs.clone(), None);
    }

    if ties.is_empty() {
        return (0, String::new());
    }
    if ties.len() > 1 && best_len < elems.len() {
        let want = assistant_element_signatures(&elems[best_len]);
        if !want.is_empty() {
            let want_set: HashSet<&str> = want.iter().map(|s| s.as_str()).collect();
            let mut matched: Vec<AnonCand> = Vec::new();
            for c in &ties {
                let active_sigs;
                let sigs: &[String] = if let Some(f) = &c.active {
                    active_sigs = f.reply_signatures();
                    active_sigs.as_slice()
                } else {
                    c.sigs.as_slice()
                };
                for s in sigs {
                    if want_set.contains(s.as_str()) {
                        matched.push(AnonCand {
                            fid: c.fid,
                            cid: c.cid.clone(),
                            sigs: c.sigs.clone(),
                            active: c.active.clone(),
                        });
                        break;
                    }
                }
            }
            if !matched.is_empty() {
                ties = matched;
            }
        }
    }
    let mut best = &ties[0];
    for c in &ties[1..] {
        if c.fid > best.fid {
            best = c;
        }
    }
    (best.fid, best.cid.clone())
}

pub(crate) fn compute_lineage_mode(
    store: &FinishedStore,
    flights: &FlightRegistry,
    f: &Flight,
    body: &[u8],
    allow_anonymous: bool,
) {
    let (elems, hashes) = hash_lineage(body);
    let tail = if elems.is_empty() {
        None
    } else {
        let last = &elems[elems.len() - 1];
        Some(last[..last.len().min(LINEAGE_TAIL_CAP)].to_vec())
    };
    f.with_inner(|i| {
        i.msg_hashes = hashes.clone();
        if let Some(t) = &tail {
            i.msg_tail = t.clone();
        }
    });
    if hashes.is_empty() {
        return;
    }
    let conv_id = f.conv_id();
    if !conv_id.is_empty() {
        let parent = find_lineage_parent(store, flights, &conv_id, f.id, &elems, &hashes);
        f.with_inner(|i| i.last_flight = parent);
        return;
    }
    if !allow_anonymous {
        return;
    }
    let (parent, parent_conv) = find_anonymous_parent(store, flights, f.id, &elems, &hashes);
    if parent != 0 && !parent_conv.is_empty() {
        f.with_inner(|i| {
            i.last_flight = parent;
            i.conv_id = parent_conv;
        });
    } else {
        f.with_inner(|i| {
            i.conv_id = format!("{ANON_CONV_PREFIX}{}", f.id);
        });
    }
}

pub fn compute_lineage(store: &FinishedStore, flights: &FlightRegistry, f: &Flight, body: &[u8]) {
    compute_lineage_mode(store, flights, f, body, false);
}

pub fn compute_anonymous_lineage(
    store: &FinishedStore,
    flights: &FlightRegistry,
    f: &Flight,
    body: &[u8],
) {
    compute_lineage_mode(store, flights, f, body, true);
}
