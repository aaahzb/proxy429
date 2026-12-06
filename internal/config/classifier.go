package config

type ClassifierSource int

const (
	ClassifierNone  ClassifierSource = iota // No classifier signature
	ClassifierCC                            // Claude Code safety check ("You are a security monitor")
	ClassifierCodex                         // Codex auto-review ("You are judging one planned coding-agent action." / "You are acting as a first-step asynchronous security reviewer.")
	ClassifierGrok                          // Grok Build auto-mode permission classifier ("You review a command that a coding agent wants to run on its user's machine.")
)

// ClassifierThinkingModeFor resolves the effective thinking policy for a classifier source:
// the per-source override (classifier_thinking_cc / classifier_thinking_codex / classifier_thinking_grok) wins;
// unset falls back to the shared classifier_thinking; "" = the request's thinking goes through untouched (and classifier
// hits stay out of convertOff2Low); "inherit" = untouched too, but the classifier request then follows its route's normal
// convertOff2Low rules, so an upstream that needs low thinking is served by that machinery instead of the classifier policy.
func ClassifierThinkingModeFor(c *Config, kind ClassifierSource) string {
	if c == nil || c.ClassifierRoute == nil {
		return ""
	}
	cr := c.ClassifierRoute
	la := LazyApplyFor(c, cr.NoLazyApply)
	// Resolve each field independently: explicit local > lazyApply > built-in empty.
	shared := cr.ClassifierThinking
	if !cr.Presence.Written("classifier_thinking", shared != "") {
		shared = ""
		if la != nil && la.Presence.Written("classifier_thinking", la.ClassifierThinking != "") {
			shared = la.ClassifierThinking
		}
	}
	cc := cr.ClassifierThinkingCC
	if !cr.Presence.Written("classifier_thinking_cc", cc != "") {
		cc = ""
		if la != nil && la.Presence.Written("classifier_thinking_cc", la.ClassifierThinkingCC != "") {
			cc = la.ClassifierThinkingCC
		}
	}
	codex := cr.ClassifierThinkingCodex
	if !cr.Presence.Written("classifier_thinking_codex", codex != "") {
		codex = ""
		if la != nil && la.Presence.Written("classifier_thinking_codex", la.ClassifierThinkingCodex != "") {
			codex = la.ClassifierThinkingCodex
		}
	}
	grok := cr.ClassifierThinkingGrok
	if !cr.Presence.Written("classifier_thinking_grok", grok != "") {
		grok = ""
		if la != nil && la.Presence.Written("classifier_thinking_grok", la.ClassifierThinkingGrok != "") {
			grok = la.ClassifierThinkingGrok
		}
	}
	if kind == ClassifierCodex && codex != "" {
		return codex
	}
	if kind == ClassifierCC && cc != "" {
		return cc
	}
	if kind == ClassifierGrok && grok != "" {
		return grok
	}
	return shared
}
