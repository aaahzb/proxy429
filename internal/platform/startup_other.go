//go:build !windows && !darwin

package platform

// ReportStartupFailure has no graphical channel on this platform; the fatal message is already on stderr, and the
// Linux build is normally run from a terminal.
func ReportStartupFailure(message string) {}
