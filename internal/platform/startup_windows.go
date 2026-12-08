//go:build windows

package platform

import (
	"golang.org/x/sys/windows"
)

// ReportStartupFailure puts a fatal startup error in front of the user. The release build uses the GUI subsystem
// (no console), so stderr and the log ring — which the web console serves — are both unreachable when the process
// dies before the HTTP server exists. A modal box is the only channel left; callers skip it in headless (-no-tray)
// runs so CI fails fast instead of blocking on a dialog nobody can dismiss.
func ReportStartupFailure(message string) {
	const (
		mbOK        = 0x00000000
		mbIconError = 0x00000010
		mbTopmost   = 0x00040000
		mbSetFg     = 0x00010000
	)
	text, err := windows.UTF16PtrFromString(message)
	if err != nil {
		return
	}
	caption, err := windows.UTF16PtrFromString("Proxy429")
	if err != nil {
		return
	}
	windows.MessageBox(0, text, caption, mbOK|mbIconError|mbTopmost|mbSetFg)
}
