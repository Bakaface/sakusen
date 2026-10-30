package service

import (
	"fmt"
	"path/filepath"
	"strings"
)

// SystemdUnit renders the systemd --user unit for spec.
func SystemdUnit(spec Spec) string {
	var b strings.Builder
	b.WriteString("[Unit]\nDescription=Sakusen daemon\n\n[Service]\nType=simple\n")
	fmt.Fprintf(&b, "ExecStart=%s daemon start\n", systemdQuote(spec.Executable))
	fmt.Fprintf(&b, "WorkingDirectory=%s\n", systemdEscape(spec.WorkingDir))
	for _, e := range spec.Env {
		fmt.Fprintf(&b, "Environment=%s\n", systemdQuote(e.Name+"="+e.Value))
	}
	b.WriteString("Restart=always\nRestartSec=10\n")
	// Only the daemon gets SIGTERM: it marks itself shutting down before
	// cancelling its agents, so their exit cannot fail tasks, and a tmux
	// server it started is left running.
	b.WriteString("KillMode=process\n")
	// Must exceed the daemon's 30s agent shutdown grace period so shutdown
	// (which resets interrupted tasks for resume) finishes before SIGKILL.
	b.WriteString("TimeoutStopSec=60\n")
	fmt.Fprintf(&b, "StandardOutput=append:%s\n", systemdEscape(spec.LogPath))
	fmt.Fprintf(&b, "StandardError=append:%s\n", systemdEscape(spec.LogPath))
	b.WriteString("\n[Install]\nWantedBy=default.target\n")
	return b.String()
}

// systemdEscape escapes systemd's % specifiers.
func systemdEscape(s string) string {
	return strings.ReplaceAll(s, "%", "%%")
}

// systemdQuote returns s as a double-quoted systemd value.
func systemdQuote(s string) string {
	s = strings.ReplaceAll(s, `\`, `\\`)
	s = strings.ReplaceAll(s, `"`, `\"`)
	return `"` + systemdEscape(s) + `"`
}

func (m *Manager) unitPath() string {
	return filepath.Join(m.ConfigHome, "systemd", "user", UnitName)
}

func (m *Manager) systemctl(args ...string) error {
	return m.run("systemctl", append([]string{"--user"}, args...)...)
}

func (m *Manager) installSystemd(spec Spec) error {
	if err := writeFile(m.unitPath(), SystemdUnit(spec)); err != nil {
		return fmt.Errorf("write unit: %w", err)
	}
	if err := m.systemctl("daemon-reload"); err != nil {
		return err
	}
	if err := m.systemctl("enable", UnitName); err != nil {
		return err
	}
	m.warnIfRunning(m.systemdActive)
	// restart starts a stopped unit and picks up a rewritten one.
	return m.systemctl("restart", UnitName)
}

func (m *Manager) uninstallSystemd() error {
	path := m.unitPath()
	if !fileExists(path) {
		_, _ = fmt.Fprintln(m.Out, "Service not installed")
		return nil
	}
	if err := m.systemctl("disable", "--now", UnitName); err != nil {
		return err
	}
	if _, err := removeFile(path); err != nil {
		return fmt.Errorf("remove unit: %w", err)
	}
	if err := m.systemctl("daemon-reload"); err != nil {
		return err
	}
	_, _ = fmt.Fprintf(m.Out, "Stopped %s and removed %s\n", UnitName, path)
	return nil
}

func (m *Manager) systemdActive() bool {
	_, err := m.Run("systemctl", "--user", "is-active", "--quiet", UnitName)
	return err == nil
}

func (m *Manager) statusSystemd() (State, error) {
	path := m.unitPath()
	return State{Kind: "systemd", Path: path, Installed: fileExists(path), Loaded: m.systemdActive()}, nil
}
