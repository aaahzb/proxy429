//go:build darwin

package platform

import "os/exec"

// ReportStartupFailure puts a fatal startup error in front of the user. A double-clicked .app has no terminal, so
// stderr and the log ring — which the web console serves — are both unreachable when the process dies before the
// HTTP server exists. osascript's alert is the system channel; the message travels as an argv item so no AppleScript
// quoting is involved. Callers skip it in headless (-no-tray) runs.
func ReportStartupFailure(message string) {
	const script = `on run argv
display alert "Proxy429" message (item 1 of argv) as critical
end run`
	_ = exec.Command("osascript", "-e", script, "--", message).Run()
}
