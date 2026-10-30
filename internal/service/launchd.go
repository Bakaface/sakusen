package service

import (
	"bytes"
	"encoding/xml"
	"fmt"
	"path/filepath"
	"strconv"
	"strings"
)

const (
	launchdThrottleInterval = 10
	// launchdExitTimeOut must exceed the daemon's 30s agent shutdown grace
	// period so SIGTERM's shutdown path (which resets interrupted tasks for
	// resume) finishes before launchd sends SIGKILL.
	launchdExitTimeOut = 60
)

// LaunchdPlist renders the LaunchAgent plist for spec.
func LaunchdPlist(spec Spec) string {
	var b strings.Builder
	b.WriteString(`<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
`)
	key := func(k string) { fmt.Fprintf(&b, "\t<key>%s</key>\n", xmlEscape(k)) }
	str := func(indent, v string) { fmt.Fprintf(&b, "%s<string>%s</string>\n", indent, xmlEscape(v)) }

	key("Label")
	str("\t", Label)
	key("ProgramArguments")
	b.WriteString("\t<array>\n")
	for _, arg := range []string{spec.Executable, "daemon", "start"} {
		str("\t\t", arg)
	}
	b.WriteString("\t</array>\n")
	key("RunAtLoad")
	b.WriteString("\t<true/>\n")
	key("KeepAlive")
	b.WriteString("\t<true/>\n")
	key("ThrottleInterval")
	fmt.Fprintf(&b, "\t<integer>%d</integer>\n", launchdThrottleInterval)
	key("ExitTimeOut")
	fmt.Fprintf(&b, "\t<integer>%d</integer>\n", launchdExitTimeOut)
	key("StandardOutPath")
	str("\t", spec.LogPath)
	key("StandardErrorPath")
	str("\t", spec.LogPath)
	key("WorkingDirectory")
	str("\t", spec.WorkingDir)
	key("EnvironmentVariables")
	b.WriteString("\t<dict>\n")
	for _, e := range spec.Env {
		fmt.Fprintf(&b, "\t\t<key>%s</key>\n", xmlEscape(e.Name))
		str("\t\t", e.Value)
	}
	b.WriteString("\t</dict>\n")
	b.WriteString("</dict>\n</plist>\n")
	return b.String()
}

func xmlEscape(s string) string {
	var buf bytes.Buffer
	_ = xml.EscapeText(&buf, []byte(s))
	return buf.String()
}

func (m *Manager) plistPath() string {
	return filepath.Join(m.Home, "Library", "LaunchAgents", Label+".plist")
}

func (m *Manager) launchdDomain() string { return "gui/" + strconv.Itoa(m.UID) }

func (m *Manager) launchdTarget() string { return m.launchdDomain() + "/" + Label }

func (m *Manager) launchdLoaded() bool {
	_, err := m.Run("launchctl", "print", m.launchdTarget())
	return err == nil
}

func (m *Manager) installLaunchd(spec Spec) error {
	path := m.plistPath()
	if err := writeFile(path, LaunchdPlist(spec)); err != nil {
		return fmt.Errorf("write plist: %w", err)
	}
	// A loaded job keeps its old definition until booted out.
	wasLoaded := m.launchdLoaded()
	if wasLoaded {
		if err := m.run("launchctl", "bootout", m.launchdTarget()); err != nil {
			return err
		}
	}
	// Clears a disable left by an earlier `launchctl disable`.
	if err := m.run("launchctl", "enable", m.launchdTarget()); err != nil {
		return err
	}
	m.warnIfRunning(func() bool { return wasLoaded })
	return m.run("launchctl", "bootstrap", m.launchdDomain(), path)
}

func (m *Manager) uninstallLaunchd() error {
	path := m.plistPath()
	loaded := m.launchdLoaded()
	if loaded {
		if err := m.run("launchctl", "bootout", m.launchdTarget()); err != nil {
			return err
		}
	}
	removed, err := removeFile(path)
	if err != nil {
		return fmt.Errorf("remove plist: %w", err)
	}
	if !loaded && !removed {
		_, _ = fmt.Fprintln(m.Out, "Service not installed")
		return nil
	}
	if loaded {
		_, _ = fmt.Fprintf(m.Out, "Unloaded %s\n", m.launchdTarget())
	}
	if removed {
		_, _ = fmt.Fprintf(m.Out, "Removed %s\n", path)
	}
	return nil
}

func (m *Manager) statusLaunchd() (State, error) {
	path := m.plistPath()
	return State{Kind: "launchd", Path: path, Installed: fileExists(path), Loaded: m.launchdLoaded()}, nil
}
