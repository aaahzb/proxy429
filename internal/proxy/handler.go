package proxy

import (
	"bufio"
	"bytes"
	"context"
	"fmt"
	"io"
	"log"
	"net/http"
	"strings"
	"time"

	"proxy429/internal/config"
	"proxy429/internal/jsonutil"
	"proxy429/internal/platform"
	"proxy429/internal/recorder"
	"proxy429/internal/translate"
)

func handler(w http.ResponseWriter, r *http.Request) {
	c := config.Current()

	// Access control: the forwarding channel only ever allows localhost — even mistakenly setting listen to 0.0.0.0 won't
	// let LAN devices freeload on the API keys configured in routes. The management endpoints (/__logs, /__config, /__reload) have their own platform.IsLocalRequest guard.
	if !platform.IsLocalRequest(r) {
		http.Error(w, "forbidden (local only)", http.StatusForbidden)
		return
	}

	// Claude Code sends HEAD /, HEAD /api/hello etc. at startup to probe connectivity.
	// Upstreams answer 404/401 for such paths, which would be misread as network unreachable/auth failure and would pollute the in-flight/finished lists.
	// Normal Anthropic API requests are all POST; a HEAD is always a probe — answer 200 directly, without creating a flight or hitting the upstream.
	if r.Method == http.MethodHead {
		w.WriteHeader(http.StatusOK)
		return
	}
	// Browsers automatically request /favicon.ico when the console page refreshes (not an API request); answer 204 directly,
	// so it isn't treated as a forwarding request — creating a flight and an upstream auth error that pollute the in-flight/finished lists.
	if r.URL.Path == "/favicon.ico" {
		w.WriteHeader(http.StatusNoContent)
		return
	}

	// Create a flight for this request: the web console shows in-flight streams (#id/elapsed/bytes).
	// ctx cancels automatically when the client disconnects (r.Context()); retry waits build on it, so a disconnect aborts retries.
	// The upstream request builds on upCtx instead (created below once the flight exists).
	ctx, cancel := context.WithCancel(r.Context())
	defer cancel()
	f := &recorder.Flight{
		ID:    recorder.Flights.NextID.Add(1),
		Start: time.Now(),
	}
	f.StageStart.Store(f.Start.UnixNano()) // Light-color timing starts at stream creation (the white light times from request receipt)
	recorder.Flights.Register(f)
	// The upstream request runs on its own context, decoupled from the client context: Codex closes the connection
	// the instant the terminal event (message_stop / response.completed) arrives, and severing the upstream then makes
	// the provider's nginx log a 499 for a response it had in fact fully sent. The watcher propagates a disconnect
	// only while delivery is incomplete (genuine mid-stream cancels still sever the upstream, so both sides record a
	// real 499); once delivered, it only arms a grace timer so the forwarding loop drains the upstream body to EOF.
	upCtx, upCancel := context.WithCancel(context.Background())
	defer upCancel()
	handlerDone := make(chan struct{})
	defer close(handlerDone)
	go func() {
		select {
		case <-ctx.Done():
			if !f.Delivered.Load() {
				upCancel()
			} else {
				time.AfterFunc(10*time.Second, upCancel) // Delivered but the upstream hangs: cap the drain so nothing leaks
			}
		case <-handlerDone:
		}
	}()
	// Internal requests from the Responses translation port carry a context marker tagging the flight's origin;
	// the web API column shows [translate]/[Response] (alongside the route-reason tag).
	if v, ok := r.Context().Value(translate.CtxKeyTranslated).(string); ok {
		f.Translated = v
	}
	// Internal requests from the Responses port carry the session identifier (prompt_cache_key) via context, anchoring the "缓存年龄" column per session.
	if v, ok := r.Context().Value(translate.CtxKeyConvID).(string); ok {
		f.ConvID = v
	}
	// The responses-raw passthrough port carries the thinking mode via context (reasoning.effort verbatim — passthrough modifies nothing,
	// so the upstream receives exactly it; the translation port's/direct port's thinking value is extracted from the Anthropic body after rewriting below).
	if v, ok := r.Context().Value(translate.CtxKeyThink).(string); ok {
		f.Think = v
	}
	// convertOff2Low upgrade modes (the Responses translation port quietly upgrading off-thinking to low / sending the downstream's
	// requested effort when history is unreplayable; see the n2l constants): the API column shows a two-tone [off->low] badge for implicit upgrades; in the forwarding loop,
	// an upstream 400 rejecting thinking falls back to one retry with thinking off (both modes are covered). The Anthropic native port
	// sets the same mode directly at its own upgrade point below (convFlag=="all"), no ctx involved.
	n2lMode, _ := r.Context().Value(translate.CtxKeyNone2Low).(int)
	// Dual-link recording: the Responses translation port's downstream-side response (the bytes actually written proxy→client) is teed
	// in full into contentDown via translatingWriter's tap; on the native port w is not a translatingWriter,
	// so the type assertion skips naturally (native streams tee their own downstream side inside forward when the two sides can differ:
	// route model write-back and/or thinking strip; identical sides aren't stored twice).
	if t, ok := w.(interface{ SetDownTap(translate.FlightTap) }); ok {
		t.SetDownTap(f)
	}
	// The search-restore context brought by the Responses translation port: proactive watermark strips count into the flight (shown as [剥N]);
	// the replay pointer stays on the flight, and the 400-fallback strip learns the conversation watermark from restore timestamps
	// (see the tool_call_id branch in the forwarding loop).
	if v, ok := r.Context().Value(translate.CtxKeySearchReplay).(*translate.SearchReplayCtx); ok && v != nil {
		f.SearchReplay = v
		if v.ProactiveCutoff > 0 {
			f.SearchStripped.Store(int32(v.ProactiveCutoff))
			log.Printf("[strip] #%d conversation watermark stripped %d replayed search blocks", f.ID, v.ProactiveCutoff)
		}
	}
	// Tag count_tokens probes: a finished stream's raw content is only {"input_tokens":N};
	// without the tag it looks like an "empty response" on the web, hard to tell a probe from an anomaly.
	if r.URL.Path == countTokensPath {
		f.CountTokens = true
	}
	// Cleanup fallback: all return paths unregister via one defer, so nothing is left behind in the in-flight list by omission.
	// After unregistering, its pass-through content (if any) is archived for the web to review among finished streams.
	defer func() {
		recorder.MarkClientGone(f, ctx)
		recorder.Flights.Unregister(f.ID)
		recorder.AddFinished(f)
	}()

	// 1. Buffer the request body for replay on retries.
	body, err := io.ReadAll(r.Body)
	if err != nil {
		log.Printf("[request] #%d %s %s failed to read body: %v", f.ID, r.Method, r.URL.Path, err)
		http.Error(w, "read body failed", http.StatusBadGateway)
		return
	}
	r.Body.Close()
	// Keep a copy of the request body for the web (which request caused this stream): this is the initial value of the proxy→upstream side;
	// each attempt of the retry loop refreshes it with the body actually sent (after a fallback rewrite, the last one wins); streams that die young
	// before dispatch (e.g. bad JSON) still have this entry body to inspect.
	f.SetReqBody(body)
	// The downstream-side (downstream→proxy) request body of dual-link recording: the translation port brings the Responses original via context
	// (necessarily different from the translated body, so always stored); native streams defer to a comparison with the first upstream-bound body and are stored only on difference.
	var downBody []byte
	clientBody := body // The client's own body: the context's downstream original on translated ports, else the entry body
	if v, ok := r.Context().Value(translate.CtxKeyReqDown).([]byte); ok && len(v) > 0 {
		f.SetReqDown(v)
		clientBody = v
	} else {
		downBody = body
	}
	// Compaction detection judges the client's own body: the translated body merges consecutive same-role items into one message, so a prompt that opens its own item no longer opens the merged message.
	f.Compaction.Store(isCompactionRequest(clientBody))     // A client context-compaction request: [Compact] badge in the console, and gates the top-level compactEffort pin below
	f.TitleRefresh.Store(isTitleRefreshRequest(clientBody)) // Grok Build's title refresh: [Title] badge in the console; with fixGrokTitleToolsMiss the tools restore below replays the parent chain's cache prefix
	if f.Compaction.Load() && c.CompactEffort != "" {
		f.SetCompactEffort(wireEffort(c.CompactEffort)) // Display-only: the model column shows [level] even when the body-side rewrite does not apply
	}
	// Anthropic port: extract the session identifier from the request body's metadata.user_id (the Responses port already carries it via context; no double parsing).
	if f.ConvID == "" {
		f.ConvID = extractConvID(body)
	}
	// Conversation lineage: hash this request's message array and link the flight to its parent
	// (same session, longest fully-contained prefix), powering the web 「#N<-M」 tag.
	// deepseek-harness's pi-ai lane sends no session identifier on the wire, so its requests fall back to a
	// content-inferred anonymous session (lineage.go) instead of staying parentless and cache-ageless.
	if f.ConvID == "" && isDeepSeekHarnessUA(r.UserAgent()) {
		recorder.ComputeAnonymousLineage(f, body)
	} else {
		recorder.ComputeLineage(f, body)
	}

	if c.LogRequestDetail {
		logRequestDetail(r, body)
	}
	// Extract model: shared by the [请求] log display and route matching. Empty for non-JSON / no model.
	origModel := extractModel(body)
	modelPart := ""
	if origModel != "" {
		modelPart = " model=" + origModel
	}
	if f.Translated == translate.TranslatedResponsesRaw {
		modelPart += " [direct:responses]"
	} else if f.Translated != "" {
		modelPart += " [translate:" + f.Translated + "]"
	}
	log.Printf("[request] #%d %s %s%s (body=%d bytes) from %s", f.ID, r.Method, r.URL.Path, modelPart, len(body), r.RemoteAddr)

	// 1.5 Apply the thinking policy on classifier hits, so classification returns fast.
	// The classifier source also feeds the routing decision: classifier routing takes priority over model routing.
	clsKind := detectClassifier(body)
	if clsKind != config.ClassifierNone {
		recorder.Stats.ClassifierHits.Add(1) // Count on match: tallied whether or not rerouted/rewritten (observing safety-check request volume)
		switch clsKind {
		case config.ClassifierCodex:
			recorder.Stats.ClassifierHitsCodex.Add(1)
		case config.ClassifierGrok:
			recorder.Stats.ClassifierHitsGrok.Add(1)
		default:
			recorder.Stats.ClassifierHitsCC.Add(1)
		}
	}
	body, clsRewrote := maybeRewriteClassifier(body)

	// The status page's 「API」 column thinking value = the thinking config actually sent upstream: extracted after the classifier rewrite, so the translation port's
	// mapped thinking is what shows (e.g. Codex effort high → on 16384), not what the client originally sent.
	// A responses-raw passthrough body is Responses format (no thinking field); its reasoning.effort
	// was already carried in via ctx above and is not overwritten here.
	if f.Think == "" {
		f.Think = extractThinkMode(body)
	}
	// Implicit-upgrade streams (downstream explicitly off → low) get their thinking value overwritten to [off->low] (extractThinkMode
	// sees the upgraded low, which can't express the quiet "downstream off, upstream on" upgrade). History-fallback thinking-on
	// (sent at the downstream's requested effort) is not overwritten: showing the requested effort is truthful (the downstream wanted thinking).
	if n2lMode == translate.N2LStealth {
		f.Think = "off->low"
	}

	// 1.6 Route matching.
	// Priority: classifier route > fast route > model route (by routes wildcard).
	// On no match: upstream=c.Upstream, authToken="" (pass through the client's token, the original logic).
	// A route-like object whose (post-lazyApply) url is empty means "no reroute": dedicated lanes stay
	// disengaged and a matched routes[] entry keeps the default upstream.
	f.SetStage(recorder.StageRoute)
	upstream := c.Upstream
	authToken := ""
	var targetModel string
	fastRouteHit := false
	convFlag := ""        // The effective route's convertOff2Low value, captured where routing settles ("" = feature off)
	routeThinkStyle := "" // The classifier lane's route-declared thinking shape ("" / auto / adaptive / budget), captured with convFlag
	routeEffort := ""     // The effective route's effort pin, captured where routing settles ("" = never touch output_config)
	// Standalone search sub-agent handling (single-request search+summary): the effective levels are resolved
	// where routing settles; the request body is transformed after the routing block.
	searchInjectLevel := ""     // ""/low/mid/high/max: inject the summary instruction into the search request itself
	searchThinkLevel := ""      // ""/off/low/mid/high/max: rewrite the search request's thinking
	searchGuardEnabled := false // Effective route's noBullshitOnEmptyStandaloneSearch; armed below only after the request is confirmed to be a standalone search
	if clsKind != config.ClassifierNone && c.ClassifierRoute != nil && c.ClassifierRoute.URL != "" {
		// Classifier route: shunt safety-check requests to the designated upstream, saving main-model quota.
		// (A url that is still empty after lazyApply materialization = no reroute: a bare
		// {"classifier_thinking":"off"} configures the thinking rewrite only.)
		cr := c.ClassifierRoute
		upstream = cr.URL
		authToken = cr.API
		if cr.Model != "" && cr.Model != origModel {
			body = replaceModelValue(body, cr.Model)
			targetModel = cr.Model
		}
		log.Printf("[route] #%d classifier%s %s -> %s (model %s -> %s)", f.ID, classifierTag(clsKind), origModel, cr.URL, origModel, cr.Model)
		f.RouteReason.Store(recorder.RouteClassifier)
		f.ConvAnchor = "classifier"
		// The route's convertOff2Low and thinking shape, resolved with the same client-model match the translation ports
		// used at translate time, so every lane agrees. convertOff2Low resolves classifier_route's own field first (an
		// explicit "off" there keeps classifier requests out of the quiet upgrade even under lazyApply), then
		// lazyApply, then the matched routes[] entry. Only a classifier policy of "inherit" acts on them below (off/low
		// own the thinking themselves): the shape lets the quiet upgrade pick adaptive+effort, matching what the
		// translation port would have sent for this route, instead of a budget shape that spends answer space.
		rr := config.MatchRouteRule(c, origModel)
		convFlag = config.ClassifierConvertOff2Low(c, rr)
		if rr != nil {
			routeThinkStyle = config.EffectiveRouteThinking(c, rr)
		}
	} else if c.FastRoute != nil && c.FastRoute.URL != "" && isFastRequest(body, r) {
		// Fast route: non-classifier requests detected with "speed":"fast" are shunted to the designated upstream.
		// (A url that is still empty after lazyApply materialization = the lane stays disengaged: the request
		// follows normal routing with the speed field untouched, as if no fast_route were configured.)
		fr := c.FastRoute
		upstream = fr.URL
		authToken = fr.API
		fastRouteHit = true
		convFlag = config.EffectiveConvertOff2Low(c, fr.ConvertOff2Low, fr.Presence.Written("convertOff2Low", fr.ConvertOff2Low != ""), fr.NoLazyApply)
		if fr.Model != "" && fr.Model != origModel {
			body = replaceModelValue(body, fr.Model)
			targetModel = fr.Model
		}
		body = removeSpeedField(body)
		log.Printf("[route] #%d fast %s -> %s (model %s -> %s)", f.ID, origModel, fr.URL, origModel, fr.Model)
		f.RouteReason.Store(recorder.RouteFast)
		f.ConvAnchor = "fast"
	} else if len(c.Routes) > 0 && origModel != "" {
		for i := range c.Routes {
			// "Fallback"/"fast_route" are reserved names (the * catch-all route, the fast channel's name in the Codex menu):
			// patterns may not match them exactly; colliding routes don't take effect (config.LoadConfig warns), so they can't intercept Codex traffic.
			if config.IsReservedRoutePattern(c.Routes[i].Pattern) {
				continue
			}
			if config.MatchModel(c.Routes[i].Pattern, origModel) {
				rr := &c.Routes[i]
				// The cache anchor key is recorded once on the routing hit (the passthrough branch passes through here too, naturally covered):
				// only same session + same route form one cache lineage, so utility hops (title generation etc.) can't steal the main conversation's anchor.
				f.ConvAnchor = "route:" + rr.Pattern
				// Responses native passthrough: this request came from the Responses port and the pre-check found the matched route has url_response_api.
				// The upstream switches to that field (the Anthropic-only image/search fallbacks and enhance-search are meaningless for it — skipped).
				if f.ResponsesRaw() {
					if rr.URLResponseAPI == "" {
						// Present at pre-check, gone now — only a hot config reload could have removed the field; say 502 explicitly instead of silently misrouting.
						log.Printf("[error] #%d Responses passthrough request hit route %q but its url_response_api is gone (config hot-reloaded?); cannot forward", f.ID, rr.Pattern)
						http.Error(w, "route lost url_response_api mid-request", http.StatusBadGateway)
						return
					}
					upstream = rr.URLResponseAPI
					authToken = rr.API
					if rr.Model != "" && rr.Model != origModel {
						body = replaceModelValue(body, rr.Model)
						targetModel = rr.Model
					}
					log.Printf("[route] #%d %s -> %s (Responses native passthrough, model %s -> %s)", f.ID, origModel, rr.URLResponseAPI, origModel, rr.Model)
					f.RouteReason.Store(recorder.RoutePattern)
					break
				}
				// Capability fallback: when the target upstream lacks image/search capability the request needs, switch to the corresponding fallback upstream.
				needImage := config.EffectiveRouteTextOnly(c, rr) && hasImage(body)
				needSearch := config.EffectiveRouteNoSearch(c, rr) && hasWebSearch(body)
				if needImage || needSearch {
					// applyFB assigns the selected fallback upstream to the current request (changing upstream/API/model).
					applyFB := func(url, api, model, label string, reason int32) {
						upstream = url
						authToken = api
						if model != "" && model != origModel {
							body = replaceModelValue(body, model)
							targetModel = model
						}
						f.RouteReason.Store(reason)
						log.Printf("[route] #%d %s %s -> %s (model %s -> %s)", f.ID, label, origModel, url, origModel, model)
					}
					sf := c.SearchFallback
					mf := c.MultimodalFallback
					// Search: hand the whole request to search_fallback, images or not (no evidence multimodal+search ever co-occur).
					//    The standalone search sub-agent behavior (summary injection / thinking rewrite, single-request mode)
					//    is resolved here and applied to the request body after the routing block. An empty (post-lazyApply)
					//    url means the fallback is not engaged, so the request degrades to the route as if sf were absent.
					if needSearch && sf != nil && sf.URL != "" {
						applyFB(sf.URL, sf.API, sf.Model, "search-fallback", recorder.RouteSearch)
						// Per field: route claudeSearch* > search_fallback > lazyApply > built-in.
						effFB := config.EffectiveFallbackSearchSettings(c, rr, sf)
						convFlag = effFB.ConvertOff2Low // The fallback's own effective flag overwrites the matched route's
						searchInjectLevel, searchThinkLevel = config.ResolveSearchBehavior(effFB)
						searchGuardEnabled = config.EffectiveSearchGuard(c, rr, sf)
						break
					}
					// Pure images (no search): use multimodal_fallback when configured and engaged (a url-less mf degrades like an absent one); search requests never land on mf (degrade to passthrough when there's no sf).
					if needImage && mf != nil && mf.URL != "" && !needSearch {
						applyFB(mf.URL, mf.API, mf.Model, "image-fallback", recorder.RouteMultimodal)
						convFlag = config.EffectiveConvertOff2Low(c, mf.ConvertOff2Low, mf.Presence.Written("convertOff2Low", mf.ConvertOff2Low != ""), mf.NoLazyApply)
						break
					}
					// Degrade: search without a usable sf, or pure images without a usable mf — pass through to the original route (the upstream handles it, possibly with an error).
				}
				// An empty url means "no reroute": the matched entry still applies its API/model/behavior
				// fields, but the request forwards to the default upstream.
				if rr.URL != "" {
					upstream = rr.URL
				}
				authToken = rr.API
				if rr.Model != "" && rr.Model != origModel {
					body = replaceModelValue(body, rr.Model)
					targetModel = rr.Model
				}
				log.Printf("[route] #%d %s -> %s (model %s -> %s)", f.ID, origModel, upstream, origModel, rr.Model)
				f.RouteReason.Store(recorder.RoutePattern)
				convFlag = config.EffectiveConvertOff2Low(c, rr.ConvertOff2Low, rr.Presence.Written("convertOff2Low", rr.ConvertOff2Low != ""), rr.NoLazyApply)
				routeThinkStyle = config.EffectiveRouteThinking(c, rr) // Same declaration the translation port reads; only the native quiet upgrade consumes it here
				routeEffort = rr.Effort                                // Captured only here: fallback/classifier/fast/Responses-raw lanes are served otherwise and never inherit it (the pin site itself exempts the quiet off->low upgrade)
				f.Effort = wireEffort(rr.Effort)                       // Display-only: the model column shows the configured pin when the body-side rewrite doesn't apply; ModelDisplay prefers a compactEffort pin on compaction requests
				searchGuardEnabled = config.EffectiveSearchGuard(c, rr, nil)
				// Enhance search / route-level claudeSearch*: when the route effectively supports search (no_search:false),
				// a standalone search sub-agent request gets the summary instruction injected into the request itself
				// and/or its thinking rewritten (single-request mode), served by the route's own upstream — the request
				// forwards to the route as usual; only the body transform after the routing block applies. Local
				// claudeSearch* fields win over the legacy enhance_search summary_* fields; lazyApply fills omitted fields.
				if hasWebSearch(body) && !config.EffectiveRouteNoSearch(c, rr) && !(config.EffectiveRouteTextOnly(c, rr) && hasImage(body)) {
					synth := config.EffectiveDirectSearchSettings(c, rr)
					searchInjectLevel, searchThinkLevel = config.ResolveSearchBehavior(synth)
					if searchInjectLevel != "" || searchThinkLevel != "" {
						log.Printf("[route] #%d enhanced search %s -> %s (model %s)", f.ID, origModel, upstream, rr.Model)
					}
				}
				break // Ordered: stop at the first hit
			}
		}
	}

	f.OrigModel = origModel
	f.TargetModel = targetModel

	// Route-level effort pin: when the upstream-bound body carries adaptive thinking, force output_config.effort to
	// the route's level whatever the client asked for (mid went to the wire as medium). A context-compaction request
	// with the top-level compactEffort set uses that level instead — it beats every route pin. Non-adaptive bodies are
	// left byte-identical, and so are bodies already at the level (forceAdaptiveEffort returns changed=false).
	// The quiet off->low upgrade owns its level: on the translated port it already rewrote an explicit thinking-off
	// body into adaptive+low before this point (n2lMode from ctx is still fresh — the native upgrade below reassigns
	// it later), and pinning that body would quietly send the client's "off" at the route level.
	pinEffort := routeEffort
	compactPin := f.Compaction.Load() && c.CompactEffort != ""
	if compactPin {
		pinEffort = c.CompactEffort
	}
	if pinEffort != "" && n2lMode != translate.N2LStealth {
		if nb, level, changed := forceAdaptiveEffort(body, pinEffort); level != "" {
			if changed {
				from := f.Think
				if compactPin {
					log.Printf("[effort] #%d compact adaptive thinking effort forced %q -> %q (compactEffort beats the route pin)", f.ID, from, level)
				} else {
					log.Printf("[effort] #%d adaptive thinking effort forced %q -> %q", f.ID, from, level)
				}
				body = nb
				f.ThinkFrom = from // Empty from renders as auto in the API column's [from->to] badge
				f.ThinkTo = level
				f.Think = level
			}
			// The translated Responses response echoes this level as its reasoning.effort: the pin
			// determines what the upstream actually runs, and Grok Build displays
			// response.reasoning.effort as each assistant turn's effort. This fires even when the body
			// already sat at the level (changed=false, e.g. the client's xhigh translating to max on
			// its own) so the echo reports the applied level. Later body-side rewrites keep the echo
			// honest - the search thinking rewrite re-sets it and the one-shot thinking-off fallback
			// clears it. Stealth mode skips this whole block, so it echoes nothing. The Anthropic
			// port's writer lacks the method, so the assertion skips naturally.
			if t, ok := w.(interface{ SetReasoningEffort(string) }); ok {
				t.SetReasoningEffort(level)
			}
		}
	}

	// Standalone search sub-agent request (single-request search+summary): inject the summary instruction into the
	// search request itself and/or rewrite its thinking, then the normal forward path takes over — the upstream
	// searches and answers in one request and its response streams through untouched (no proxy-side synthesis; only
	// when a thinking rewrite turned thinking on for a client that never asked for it are the returning thinking
	// blocks stripped, convertOff2Low-style, so that client keeps seeing a thinking-off response).
	// Three detections share the badge and the thinking rewrite: Claude Code's marker opens the final user message,
	// a Grok Build search sub-request is structural — the client's own body declares only hosted web_search tools
	// and one fresh query — and the proxy's own /alpha/search turn carries a context marker (Codex may send
	// conversation input with the SearchRequest, which defeats the structural signature). Summary injection rides
	// on the marker protocol only (the structural/alpha hits have no marker span to inject after). Badge every hit
	// ([Search] in the model column), even when no rewrite applies.
	//
	// The empty-search guard covers all three shapes, each at the boundary its protocol makes replaceable:
	// the marker shape on the native Anthropic port replaces a buffered SSE stream (f.SearchGuardArmed, forward.go),
	// while the structural and alpha shapes are Responses-port requests whose answer is a one-shot Responses object
	// — the translating writer builds it and swaps it before the bytes leave the proxy (ArmSearchGuard below).
	// The guard never touches the request body: it is judged from the upstream response alone.
	markerSearch := hasSearchSubagentMarker(body)
	alphaSearch, _ := r.Context().Value(translate.CtxKeyAlphaSearch).(bool)
	structuralSearch := !markerSearch && !alphaSearch && isStandaloneSearchRequest(clientBody)
	if markerSearch || structuralSearch || alphaSearch {
		f.SearchMarker = true
		if markerSearch {
			f.SearchGuardArmed = searchGuardEnabled
		} else if searchGuardEnabled {
			// Responses-port standalone search: only the translated lane has a client-bound payload this writer
			// owns (the raw-passthrough lane forwards the upstream body verbatim and skips naturally). A streaming
			// client is out of scope: its deltas are already on the wire when the verdict would land.
			if t, ok := w.(interface {
				ArmSearchGuard(string, func(int))
			}); ok {
				id := f.ID
				t.ArmSearchGuard(searchGuardFixedText, func(discarded int) {
					f.SearchGuard = true
					log.Printf("[search-guard] #%d standalone search returned no results; discarded %s of translated answer and answered with the fixed no-results text", id, recorder.HumanBytes(int64(discarded)))
				})
			}
		}
		if searchThinkLevel != "" {
			thinkFrom := f.Think
			if thinkFrom == "off->low" {
				thinkFrom = "off" // Stealth-upgrade display sentinel, not a thinking value: the rewrite badge reads [off->search level]
			}
			if nb, applied, ok := rewriteSearchThinking(body, searchThinkLevel); ok {
				body = nb
				f.ThinkFrom = thinkFrom // Empty from renders as auto in the API column's [from->to] badge
				f.ThinkTo = searchThinkLevel
				if searchThinkLevel != "off" && (thinkFrom == "" || thinkFrom == "off") {
					// The client never asked for thinking (absent or explicitly off) but the rewrite turned it on:
					// strip the returning thinking blocks (the convertOff2Low machinery) so the client stays unaware.
					f.StripThinking.Store(true)
				}
				// The client-facing effort echo follows the final body (same "later rewrites win" contract as
				// the badge): this rewrite replaced the thinking shape wholesale, overriding any pin's level.
				if applied == "off" {
					if t, ok := w.(interface{ ClearReasoningEffort() }); ok {
						t.ClearReasoningEffort()
					}
				} else if t, ok := w.(interface{ SetReasoningEffort(string) }); ok {
					t.SetReasoningEffort(applied)
				}
			} else {
				log.Printf("[searchsum] #%d thinking rewrite to %q abandoned (body unparsable or unknown level); request kept as sent", f.ID, searchThinkLevel)
				searchThinkLevel = ""
			}
		}
		if markerSearch {
			var instructions []string
			if searchInjectLevel != "" {
				instructions = append(instructions, summaryLevelConfig(searchInjectLevel, searchMarkerQuery(body)))
			}
			if len(instructions) > 0 {
				instr := strings.Join(instructions, "\n\n")
				if nb, ok := injectAfterMarker(body, instr); ok {
					body = nb
					f.SearchPrompt = instr // The status page shows the injected instruction on hover over the model cell
					f.SearchLevel = searchInjectLevel
				}
			}
		}
		// The structural and alpha paths never inject (see above); report the level actually applied.
		injectApplied := searchInjectLevel
		if structuralSearch || alphaSearch {
			injectApplied = ""
		}
		if injectApplied != "" || searchThinkLevel != "" {
			f.Think = extractThinkMode(body) // The status page's 「API」 column reflects the rewritten thinking
			kind := "marker"
			if alphaSearch {
				kind = "codex-alpha"
			} else if structuralSearch {
				kind = "structural"
			}
			log.Printf("[searchsum] #%d standalone search sub-agent request (%s): summary-level=%q thinking=%q (single-request)", f.ID, kind, injectApplied, searchThinkLevel)
		}
	}

	// upstream may be left empty (with a pattern:"*" catch-all, the default upstream goes unused); still empty here
	// means no route matched and no default upstream is configured — retrying is pointless, so answer 502 with the reason spelled out.
	if upstream == "" {
		log.Printf("[error] #%d no route matched and default upstream is empty; cannot forward", f.ID)
		http.Error(w, "no route matched and upstream is empty", http.StatusBadGateway)
		return
	}

	// The upstream grouping key is recorded once with the route's final values (the grouping dimension for observed cache lifetime: url+model, other parameters ignored).
	{
		m := targetModel
		if m == "" {
			m = origModel
		}
		f.UpstreamKey = upstream + "|" + m
		// The search-envelope ownership triple is injected with the route's final values (only the Responses translation port's
		// translatingWriter has this method; the Anthropic port's type assertion fails and skips naturally). The key uses the token actually in effect:
		// when the route key is empty, the client's Authorization is what gets passed through — same semantics as the replay side's effectiveKey.
		if t, ok := w.(interface{ SetSearchTriple(string, string, string) }); ok {
			effKey := authToken
			if effKey == "" {
				effKey = r.Header.Get("Authorization")
			}
			t.SetSearchTriple(upstream, effKey, m)
		}
	}

	// Grok Build 1.x title refresh (fixGrokTitleToolsMiss): the refresh replays the whole conversation without
	// the tools list, so its prompt diverges from the main chain's cached prefix at token 0. Copy the
	// lineage parent's tools block verbatim into the refresh so [tools -> system -> messages] matches the
	// cache again (see restoreTitleTools). Only that legacy replay takes the splice; 2.0's title side calls
	// never replay the conversation. The [Title] badge shows regardless of this option.
	if f.TitleRefresh.Load() && c.FixGrokTitleToolsMiss && f.LastFlight != 0 && isLegacyTitleRefreshRequest(clientBody) {
		if nb, n, ok, reason := restoreTitleTools(body, f.LastFlight, f.Translated); ok {
			log.Printf("[titlefix] #%d title refresh restored %d tools from parent #%d (body %d->%d bytes)", f.ID, n, f.LastFlight, len(body), len(nb))
			body = nb
		} else {
			log.Printf("[titlefix] #%d title refresh kept as sent: %s (parent #%d)", f.ID, reason, f.LastFlight)
		}
	}

	// convertOff2Low="all" native-port upgrade: an explicit downstream thinking-off is quietly sent upstream as low thinking,
	// with thinking blocks stripped from the response (the client stays unaware). Other Responses-port requests already carry
	// their own upgrade decision via ctx. The classifier "low" policy composes the same machinery (clsLow): maybeRewriteClassifier
	// already normalized thinking to off above (or passed the body through untouched when it already carried the target effect —
	// for an already-off request the upgrade below is the one real rewrite, so it is counted here rather than in the off phase).
	// clsMode is the resolved classifier policy for this source ("" = unset), read once here so the rewrite gate below
	// agrees with maybeRewriteClassifier. "inherit" means reroute only: no classifier rewrite, but the classified request
	// still takes its route's convertOff2Low quiet upgrade, so an upstream that rejects thinking-off is served low thinking
	// without the client noticing. Unset ("") keeps classifier hits out of convertOff2Low: it promises the request's thinking
	// passes through as-is, all the way to the wire.
	clsMode := ""
	if clsKind != config.ClassifierNone {
		clsMode = config.ClassifierThinkingModeFor(c, clsKind)
	}
	clsLow := clsMode == "low"
	inheritCls := clsMode == "inherit"
	if clsLow || (convFlag == "all" && (clsKind == config.ClassifierNone || inheritCls) && f.Translated == "" && r.URL.Path == "/v1/messages") {
		effModel := targetModel
		if effModel == "" {
			effModel = origModel
		}
		if nb, upgraded, abandoned := translate.MaybeUpgradeOffToLow(body, effModel, routeThinkStyle); upgraded {
			if clsLow && !clsRewrote {
				// The off phase passed this already-off request through untouched: the upgrade here is the one real rewrite, so it counts here.
				recorder.Stats.ClassifierRewrites.Add(1)
				switch clsKind {
				case config.ClassifierCodex:
					recorder.Stats.ClassifierRewritesCodex.Add(1)
				case config.ClassifierGrok:
					recorder.Stats.ClassifierRewritesGrok.Add(1)
				default:
					recorder.Stats.ClassifierRewritesCC.Add(1)
				}
			}
			if clsLow {
				log.Printf("[off->low] #%d classifier%s thinking-off quietly upgraded to low thinking (body %d->%d bytes); thinking blocks stripped on return", f.ID, classifierTag(clsKind), len(body), len(nb))
			} else if inheritCls {
				log.Printf("[off->low] #%d classifier%s inherit: route convertOff2Low upgraded explicit thinking-off to low thinking (body %d->%d bytes); thinking blocks stripped on return", f.ID, classifierTag(clsKind), len(body), len(nb))
			} else {
				log.Printf("[off->low] #%d explicit thinking-off quietly upgraded to low thinking (body %d->%d bytes); thinking blocks stripped on return", f.ID, len(body), len(nb))
			}
			body = nb
			n2lMode = translate.N2LStealth // Reuses the one-shot 400 fallback below (retreat to thinking-off if the upstream rejects thinking)
			f.Think = "off->low"
			f.StripThinking.Store(true)
		} else if abandoned {
			// max_tokens is never rewritten: the request's own output ceiling could not fit low thinking, so it
			// stays thinking-off (set classifier_route.convertOff2Low "translate"/"all" only where the ceiling allows it).
			log.Printf("[off->low] #%d upgrade abandoned: max_tokens too small for low thinking (client's ceiling left untouched); request stays thinking-off", f.ID)
		}
	}

	// 1.7 Global stream-conversion (convertAlltoStream): when on, all non-streaming requests are sent upstream as streams;
	// the complete SSE stream is collected and rebuilt into a non-streaming JSON returned to the client in one shot (transparent to the client; the web monitors streaming/first-byte/tok/s).
	// Only the Anthropic Messages API (/v1/messages) is converted: OpenAI-compatible paths have a different SSE format and can't be rebuilt.
	convertToStream := false
	if c.ConvertAllToStream && r.URL.Path == "/v1/messages" {
		if stream, ok := getBoolField(body, "stream"); !ok || !stream {
			body = forceStreamTrue(body)
			convertToStream = true
			log.Printf("[streamify] #%d non-streaming request sent upstream as streaming (stream:%v -> true)", f.ID, stream)
		}
	}

	deadline := time.Now().Add(time.Duration(c.TotalBudgetSec * float64(time.Second)))
	// headersSent: whether the 200 + SSE headers have been sent to the client (set true on the first retry's keepalive).
	// Once true, later successful forwards skip WriteHeader/copyHeaders (headers already sent), and retries-exhausted sends an SSE error instead.
	headersSent := false
	var flusher http.Flusher // Assigned by startSSEKeepalive once keepalive starts
	pingInterval := time.Duration(c.PingIntervalSec * float64(time.Second))

	searchStripped := false          // Whether a stripped-block retry already happened after the upstream rejected a replayed search id (fail-soft gets only one chance)
	var pendingSearchWater time.Time // Watermark awaiting proof: learned only once a strip retry triggered by the ambiguous thinking signature comes back clean
	for attempt := 0; attempt <= c.MaxRetries; attempt++ {
		// Entering the [尝试N] stage: the web 「状态」 column shows the attempt number (awaiting the upstream's first byte).
		f.Attempt.Store(int32(attempt + 1))
		f.SetStage(recorder.StageAttempt)
		// 2. Build the request bound upstream.
		// A passthrough stream's upstream is the base given in url_response_api (…/coding, …/v1, or a full …/v1/responses all work);
		// the client path must not be copied verbatim (it's /v1/responses — appending it to the base would double or misjoin) — only the difference is appended per the base's shape.
		upPath := r.URL.Path
		if f.ResponsesRaw() {
			upPath = responsesAPIPath(upstream)
		}
		// Dual-link recording: the proxy→upstream side takes the body actually sent on this attempt (overwriting the entry initial value;
		// a fallback rewrite naturally refreshes it); a native stream's downstream side is stored only when rewriting makes it differ from the upstream-bound body — identical text is never stored twice.
		f.SetReqBody(body)
		if downBody != nil && !bytes.Equal(downBody, body) {
			f.SetReqDown(downBody)
			downBody = nil // The client's original doesn't change; storing it once suffices
		}
		upReq, err := http.NewRequestWithContext(upCtx, r.Method, upstream+upPath, bytes.NewReader(body))
		if err != nil {
			log.Printf("[error] failed to build upstream request: %v", err)
			http.Error(w, "build request failed", http.StatusBadGateway)
			return
		}
		upReq.URL.RawQuery = r.URL.RawQuery
		copyHeaders(upReq.Header, r.Header)
		upReq.Header.Set("Accept-Encoding", "identity") // Disable compression so the response body is easy to inspect
		upReq.Host = ""                                 // Let Go set Host automatically from Upstream
		// On a route hit, overwrite the auth header with the target API key (deleting the original Authorization/x-api-key, so the client's token isn't passed through to the target upstream).
		if authToken != "" {
			upReq.Header.Del("Authorization")
			upReq.Header.Del("x-api-key")
			upReq.Header.Set("Authorization", "Bearer "+authToken)
		}
		// On a fast-route hit, delete the Anthropic-Beta header (fast-mode-2026-02-01 included); the upstream doesn't support it.
		if fastRouteHit {
			upReq.Header.Del("Anthropic-Beta")
		}

		// Sent upstream, entering the "awaiting first byte" stage: the status light turns yellow (waiting++).
		recorder.Stats.Mu.Lock()
		recorder.Stats.Waiting++
		recorder.Stats.Mu.Unlock()
		tSend := time.Now()                    // Request send time, for first-byte latency
		f.AttemptStart.Store(tSend.UnixNano()) // attemptMs times from this send moment (re-stamped here after backoff zeroed it)
		resp, err := recorder.Client.Do(upReq)
		// Leave the waiting stage as soon as a response (or timeout/error) arrives.
		recorder.Stats.Mu.Lock()
		recorder.Stats.Waiting--
		recorder.Stats.Mu.Unlock()

		// Case 0: network-layer error.
		if err != nil {
			log.Printf("[attempt %d] #%d request error: %v", attempt+1, f.ID, err)
			// A tray-icon double-click abort (ctx cancel) doesn't retry; end directly.
			if ctx.Err() != nil {
				if headersSent {
					return // Keepalive headers already sent, client disconnected; end directly
				}
				http.Error(w, "client canceled", http.StatusServiceUnavailable)
				return
			}
			if attempt < c.MaxRetries && time.Now().Before(deadline) {
				wait := computeBackoff(nil, attempt)
				if !time.Now().Add(wait).After(deadline) {
					log.Printf("[retry] waiting %v before retry (budget left %v)", wait, time.Until(deadline).Round(time.Millisecond))
					recorder.Stats.StatusRetries.Add(1) // Live status row count: retries (network error/timeout)
					recorder.Stats.AddModelRetry(f.RealModel())
					f.Attempt.Store(int32(attempt + 2)) // Advance the attempt number to the next try during backoff
					f.AttemptStart.Store(0)             // In backoff: no attempt in flight (attemptMs reads -1)
					if !headersSent && !convertToStream {
						// A convertToStream client expects a non-streaming response; SSE keepalives would pollute it, so wait silently.
						flusher = startSSEKeepalive(w, f, "network error")
						headersSent = true
					}
					if !sleepWithPing(ctx, w, flusher, wait, pingInterval, f) {
						return // Client disconnected; stop retrying
					}
					continue
				}
			}
			// Retries exhausted on timeouts/network errors: pass through a 503 so Claude Code retries on its own (the SDK has built-in 5xx retries).
			log.Printf("[passthrough] timed out or retries exhausted; passing 503 through to the client: %v", err)
			if headersSent {
				writeSSEError(w, flusher, "upstream timeout/error: "+err.Error(), f)
				return
			}
			http.Error(w, "upstream timeout/error: "+err.Error(), http.StatusServiceUnavailable)
			return
		}

		// Print the status code unconditionally, so diagnosis can see exactly what came back.
		log.Printf("[attempt %d] upstream response status: %d", attempt+1, resp.StatusCode)

		// Case A: the HTTP status code itself demands a retry (a real 429/5xx).
		if shouldRetry(resp.StatusCode) {
			if attempt < c.MaxRetries && time.Now().Before(deadline) {
				wait := computeBackoff(resp, attempt)
				if !time.Now().Add(wait).After(deadline) {
					log.Printf("[retry] status %d; waiting %v before retry (budget left %v)", resp.StatusCode, wait, time.Until(deadline).Round(time.Millisecond))
					recorder.Stats.StatusRetries.Add(1) // Live status row count: retries (status code)
					recorder.Stats.AddModelRetry(f.RealModel())
					f.Attempt.Store(int32(attempt + 2)) // Advance the attempt number to the next try during backoff
					f.AttemptStart.Store(0)             // In backoff: no attempt in flight (attemptMs reads -1)
					resp.Body.Close()
					if !headersSent && !convertToStream {
						// A convertToStream client expects a non-streaming response; SSE keepalives would pollute it, so wait silently.
						flusher = startSSEKeepalive(w, f, fmt.Sprintf("status %d", resp.StatusCode))
						headersSent = true
					}
					if !sleepWithPing(ctx, w, flusher, wait, pingInterval, f) {
						return // Client disconnected; stop retrying
					}
					continue
				}
			}
			log.Printf("[passthrough] attempts or budget exhausted; passing through status %d", resp.StatusCode)
			if headersSent {
				resp.Body.Close()
				writeSSEError(w, flusher, fmt.Sprintf("upstream status %d", resp.StatusCode), f)
				return
			}
			forward(w, resp, nil, bufio.NewReader(resp.Body), f, false)
			return
		}

		// Case B: a status not retried by code (usually 200), but an error may hide in the response body (SSE stream).
		br := bufio.NewReader(resp.Body)
		head := peekHead(br, 8192)
		tFirstByte := time.Now() // The moment the first body data byte arrives ("first token out")

		if headHasError(head) {
			// The search-envelope restore was rejected by the upstream: strip the replayed search blocks from the request
			// and retry once immediately — a failed restore automatically degrades to "no restore".
			// No backoff budget is burned (attempt-- cancels the loop's increment, so it doesn't count as a retry and works even with MaxRetries=0),
			// and this 400 must not be passed to the client.
			// Two rejection signatures so far:
			//   - tool_call_id: Kimi's search registry no longer recognizes this old id (the error names the id).
			//   - content[].thinking: DeepSeek's Anthropic layer, in thinking mode, cannot take back the
			//     web_search_tool_result blocks it produced itself and rejects the whole message with a misleading
			//     "must be passed back" error (field test 2026-12-05: the identical body returns 200 with the search
			//     pair removed, or with thinking disabled — the replayed blocks are the trigger, not a missing
			//     thinking block). This wording is therefore ambiguous: a genuinely dropped thinking block reports
			//     the same text, so this trigger defers the watermark to the clean-head site below and only backs it
			//     when the strip demonstrably fixed the request.
			kimiNoID := bytes.Contains(head, []byte("tool_call_id"))
			thinkingMask := bytes.Contains(head, []byte("content[].thinking"))
			if !searchStripped && (kimiNoID || thinkingMask) {
				if nb, n, ok := translate.StripSearchBlocksInBody(body); ok {
					f.SearchStripped.Add(int32(n))
					// Learn the conversation watermark: take the oldest seal-in timestamp among the envelopes restored this round — the registry
					// evicts by age, so if the oldest was rejected, everything older is dead too; strip by default from now on, no more 400s.
					water := ""
					if f.SearchReplay != nil && len(f.SearchReplay.Restored) > 0 {
						oldest := f.SearchReplay.Restored[0]
						for _, ts := range f.SearchReplay.Restored[1:] {
							if ts.Before(oldest) {
								oldest = ts
							}
						}
						if kimiNoID {
							translate.LearnSearchCutoff(f.SearchReplay.ConvID, oldest)
							water = fmt.Sprintf(", conversation watermark learned as %s", oldest.Format("01-02 15:04:05"))
						} else {
							pendingSearchWater = oldest
							water = ", watermark pending until this strip proves out"
						}
					}
					log.Printf("[fallback] #%d upstream rejected the replayed search id (HTTP %d); stripped %d search blocks and retried%s", f.ID, resp.StatusCode, n, water)
					recorder.Stats.StatusRetries.Add(1)
					recorder.Stats.AddModelRetry(f.RealModel())
					body = nb
					searchStripped = true
					attempt--
					resp.Body.Close()
					continue
				}
			}
			// Thinking over a no-thinking-block history was rejected by the upstream (the n2l modes send thinking on purpose here — the
			// stealth upgrade's low and the try-on mode's requested level; the rejection is effort-agnostic, rejecting "unsigned history
			// with thinking on"): switch thinking back off and retry once immediately — the downstream wanted thinking off anyway (or at
			// most accepts it off), so it's semantically lossless; no backoff budget burned (attempt--, same as the search-strip fallback).
			// After the fallback the upstream receives thinking-off, so the response carries no thinking blocks and response-side stripping has nothing to do;
			// the [from->to] badge is cleared with it so the API column shows the truthful final value.
			if n2lMode != translate.N2LNone && bytes.Contains(head, []byte("thinking")) {
				if nb, ok := disableThinkingInBody(body); ok {
					// The stripped body was rejected again, so the strip did not fix this request; what makes
					// the retry below succeed is the thinking-off retreat, not the strip. Drop the pending
					// watermark instead of blaming the search envelopes for a thinking-mode rejection.
					pendingSearchWater = time.Time{}
					if n2lMode == translate.N2LTryOn {
						log.Printf("[fallback] #%d upstream rejected thinking over a no-thinking-block history (HTTP %d); reverted to thinking-off and retried", f.ID, resp.StatusCode)
					} else {
						log.Printf("[fallback] #%d upstream rejected the low-thinking upgrade (HTTP %d); reverted to thinking-off and retried", f.ID, resp.StatusCode)
					}
					recorder.Stats.StatusRetries.Add(1)
					recorder.Stats.AddModelRetry(f.RealModel())
					body = nb
					// A native-port upgrade may also have set reasoning_effort:"low"; the belt-and-braces off form is "none"
					// (jsonutil.SetTopLevelJSONValue appends the key when absent — harmless, same shape as the classifier rewrite).
					if nb2, ok2 := jsonutil.SetTopLevelJSONValue(body, "reasoning_effort", []byte(`"none"`)); ok2 {
						body = nb2
					}
					n2lMode = translate.N2LNone
					f.Think = extractThinkMode(body)
					f.ThinkFrom, f.ThinkTo = "", "" // A stale [from->to] badge would claim a rewrite the retried thinking-off body no longer carries
					f.StripThinking.Store(false)    // The retried response is genuinely thinking-off; there is nothing left to strip
					// The client-facing effort echo must not claim a level the thinking-off retry no longer applies.
					if t, ok := w.(interface{ ClearReasoningEffort() }); ok {
						t.ClearReasoningEffort()
					}
					attempt--
					resp.Body.Close()
					continue
				}
			}
			// A deterministic 4xx (e.g. a 400 invalid_request_error: bad JSON, unsigned thinking history, a
			// rejected key) is a verdict the same bytes will get again — retrying cannot change it. Pass the
			// upstream's error through immediately instead of falling into the in-body retry path below,
			// which froze the client behind the whole retry budget (minutes of keepalive pings) before the
			// same error surfaced. Transient statuses keep the old behavior: 408/425/429 and every 5xx
			// (overloads such as Anthropic's 529 included) are still retried here or in Case A even when
			// absent from retry_status_codes.
			if deterministic4xx(resp.StatusCode) {
				log.Printf("[passthrough] #%d upstream status %d is a deterministic 4xx; passing the error through", f.ID, resp.StatusCode)
				if headersSent {
					resp.Body.Close()
					writeSSEUpstreamError(w, flusher, fmt.Sprintf("upstream status %d: %s", resp.StatusCode, firstLine(head)), f, resp.StatusCode)
					return
				}
				forward(w, resp, head, br, f, false)
				return
			}
			log.Printf("[error] status %d but response body contains an error: %s", resp.StatusCode, firstLine(head))
			if attempt < c.MaxRetries && time.Now().Before(deadline) {
				wait := computeBackoff(resp, attempt)
				if !time.Now().Add(wait).After(deadline) {
					log.Printf("[retry] waiting %v before retry (budget left %v)", wait, time.Until(deadline).Round(time.Millisecond))
					recorder.Stats.StatusRetries.Add(1) // Live status row count: retries (in-body error on 200)
					recorder.Stats.AddModelRetry(f.RealModel())
					f.Attempt.Store(int32(attempt + 2)) // Advance the attempt number to the next try during backoff
					f.AttemptStart.Store(0)             // In backoff: no attempt in flight (attemptMs reads -1)
					resp.Body.Close()
					if !headersSent && !convertToStream {
						// A convertToStream client expects a non-streaming response; SSE keepalives would pollute it, so wait silently.
						flusher = startSSEKeepalive(w, f, "in-body error")
						headersSent = true
					}
					if !sleepWithPing(ctx, w, flusher, wait, pingInterval, f) {
						return // Client disconnected; stop retrying
					}
					continue
				}
			}
			log.Printf("[passthrough] attempts or budget exhausted; passing through the in-body error")
			if headersSent {
				resp.Body.Close()
				writeSSEError(w, flusher, "upstream stream error after retries", f)
				return
			}
			forward(w, resp, head, br, f, false)
			return
		}

		// The upstream took the stripped retry: the ambiguous thinking-signature strip was the fix, so its watermark
		// can be trusted now (the no-fix case falls through the error path above and never learns).
		if !pendingSearchWater.IsZero() {
			if f.SearchReplay != nil {
				translate.LearnSearchCutoff(f.SearchReplay.ConvID, pendingSearchWater)
			}
			log.Printf("[fallback] #%d stripped retry succeeded; conversation watermark learned as %s", f.ID, pendingSearchWater.Format("01-02 15:04:05"))
			pendingSearchWater = time.Time{}
		}

		// Case C: normal response, passed through. First-byte latency / streaming duration / output_tokens enter the sliding window.
		log.Printf("[response] passed through normally (%d attempts)", attempt+1)
		// With an engaged fast_route (non-empty url), inject fake fast rate-limit headers into every normal
		// response, so Claude Code's /fast pre-check believes fast mode is available. A url-less fast_route
		// is not engaged, so it must not advertise the availability either.
		if c.FastRoute != nil && c.FastRoute.URL != "" {
			now := time.Now().Format(time.RFC3339)
			resp.Header.Set("anthropic-fast-output-tokens-remaining", "999999")
			resp.Header.Set("anthropic-fast-input-tokens-remaining", "999999")
			resp.Header.Set("anthropic-fast-output-tokens-reset", now)
			resp.Header.Set("anthropic-fast-input-tokens-reset", now)
		}
		// A convertToStream request: the upstream streams SSE back; collect the full stream, rebuild non-streaming JSON, and return it in one shot
		// (the web in-flight view stays live; stats match ordinary streaming requests). If the upstream didn't stream (JSON), fall through to passthrough below.
		if convertToStream && strings.Contains(resp.Header.Get("Content-Type"), "text/event-stream") {
			ok, out := collectStreamToJSON(w, resp, head, br, f)
			if ok {
				// Stats match ordinary streaming passthrough: first-byte latency / streaming duration / tok/s.
				tEnd := time.Now()
				recorder.Stats.PushFirstByte(int64(tFirstByte.Sub(tSend).Milliseconds()))
				recorder.Stats.PushThroughput(int64(tEnd.Sub(tFirstByte).Milliseconds()), out)
				firstByteMs := tFirstByte.Sub(tSend).Milliseconds()
				streamMs := tEnd.Sub(tFirstByte).Milliseconds()
				var tps float64
				if streamMs > 0 {
					tps = float64(out) / (float64(streamMs) / 1000.0)
				}
				f.FirstByteMs = firstByteMs
				f.TPS = tps
				log.Printf("[flight] #%d TTFT %.2fs stream %.2fs %d tok %.1f tok/s",
					f.ID, float64(firstByteMs)/1000, float64(streamMs)/1000, out, tps)
				return
			}
			// Stream broke midway: the client has received nothing yet; after backoff, retry the whole thing (resend the streaming request, drain again).
			log.Printf("[streamify] #%d upstream stream incomplete; retrying", f.ID)
			recorder.Stats.StatusRetries.Add(1)
			recorder.Stats.AddModelRetry(f.RealModel())
			if attempt < c.MaxRetries && time.Now().Before(deadline) {
				wait := computeBackoff(resp, attempt)
				if !time.Now().Add(wait).After(deadline) {
					f.Attempt.Store(int32(attempt + 2))
					f.AttemptStart.Store(0) // In backoff: no attempt in flight (attemptMs reads -1)
					if !sleepWithPing(ctx, w, flusher, wait, pingInterval, f) {
						return // Client disconnected; stop retrying
					}
					continue
				}
			}
			// Retries exhausted: the client expects non-streaming JSON; pass through a 502 and let it handle it.
			log.Printf("[passthrough] attempts or budget exhausted; streamified flow incomplete, passing through 502")
			http.Error(w, "upstream stream interrupted after retries", http.StatusBadGateway)
			return
		}
		recorder.Stats.PushFirstByte(int64(tFirstByte.Sub(tSend).Milliseconds()))
		out := forward(w, resp, head, br, f, headersSent)
		tEnd := time.Now()
		recorder.Stats.PushThroughput(int64(tEnd.Sub(tFirstByte).Milliseconds()), out)
		// Per-stream stats: this stream's first-byte latency + streaming tok/s (distinct from the status row's sliding-window averages).
		firstByteMs := tFirstByte.Sub(tSend).Milliseconds()
		streamMs := tEnd.Sub(tFirstByte).Milliseconds()
		var tps float64
		if streamMs > 0 {
			tps = float64(out) / (float64(streamMs) / 1000.0)
		}
		f.FirstByteMs = firstByteMs
		f.TPS = tps
		log.Printf("[flight] #%d TTFT %.2fs stream %.2fs %d tok %.1f tok/s",
			f.ID, float64(firstByteMs)/1000, float64(streamMs)/1000, out, tps)
		return
	}
}
