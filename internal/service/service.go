// Package service installs the Sakusen daemon as a supervised user service:
// a launchd LaunchAgent on macOS, a systemd --user unit on Linux.
package service

import (
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
)

const (
	// Label is the launchd job label.
	Label = "com.bakaface.sakusen.daemon"
	// UnitName is the systemd --user unit name.
	UnitName = "sakusen.service"
)

// ErrUnsupported is returned on operating systems without a supported service manager.
var ErrUnsupported = errors.New("service install is supported on macOS (launchd) and Linux (systemd) only")

// EnvVar is one environment variable baked into the service definition.
type EnvVar struct {
	Name  string
	Value string
}

// Spec describes what the service runs.
type Spec struct {
	Executable string
	LogPath    string
	WorkingDir string
	Env        []EnvVar
}

// NewSpec builds a Spec from the invoking shell's environment. Only PATH, HOME
// and XDG_CONFIG_HOME are captured: XDG_CONFIG_HOME moves the daemon's data
// dir, so the daemon and the CLI must agree on it. Secrets are never captured.
func NewSpec(executable, logPath string, getenv func(string) string, home string) (Spec, error) {
	if strings.Contains(executable, "/go-build") {
		return Spec{}, fmt.Errorf("executable %s looks like a 'go run' temporary binary; install sakusen and run 'sakusen daemon install' from the installed binary", executable)
	}
	path := getenv("PATH")
	if path == "" {
		return Spec{}, errors.New("PATH is empty; run install from a shell with the PATH your agents need")
	}
	env := []EnvVar{{"PATH", path}, {"HOME", home}}
	if xdg := getenv("XDG_CONFIG_HOME"); xdg != "" {
		env = append(env, EnvVar{"XDG_CONFIG_HOME", xdg})
	}
	return Spec{Executable: executable, LogPath: logPath, WorkingDir: home, Env: env}, nil
}

// Runner runs an OS command and returns its combined output.
type Runner func(name string, args ...string) ([]byte, error)

// ExecRunner runs commands for real.
func ExecRunner(name string, args ...string) ([]byte, error) {
	return exec.Command(name, args...).CombinedOutput()
}

// State reports the installed service.
type State struct {
	Kind      string // "launchd" or "systemd"
	Path      string
	Installed bool // the plist / unit file exists
	Loaded    bool // launchctl print / systemctl is-active succeeded
}

// Manager installs, removes and inspects the service.
type Manager struct {
	GOOS       string
	UID        int
	Home       string
	ConfigHome string // XDG_CONFIG_HOME or ~/.config
	Run        Runner
	Out        io.Writer
	// Probe reports whether a daemon is already listening; nil skips the check.
	Probe func() bool
}

// NewManager returns a Manager for the current user and OS.
func NewManager(out io.Writer) (*Manager, error) {
	home, err := os.UserHomeDir()
	if err != nil {
		return nil, err
	}
	configHome := os.Getenv("XDG_CONFIG_HOME")
	if configHome == "" {
		configHome = filepath.Join(home, ".config")
	}
	return &Manager{
		GOOS:       runtime.GOOS,
		UID:        os.Getuid(),
		Home:       home,
		ConfigHome: configHome,
		Run:        ExecRunner,
		Out:        out,
	}, nil
}

// Install writes the service definition and (re)starts the service.
func (m *Manager) Install(spec Spec) error {
	switch m.GOOS {
	case "darwin", "linux":
	default:
		return ErrUnsupported
	}
	if err := os.MkdirAll(filepath.Dir(spec.LogPath), 0755); err != nil {
		return fmt.Errorf("create log directory: %w", err)
	}
	if m.GOOS == "darwin" {
		return m.installLaunchd(spec)
	}
	return m.installSystemd(spec)
}

// Uninstall stops the service and removes its definition. Uninstalling a
// service that is not installed succeeds.
func (m *Manager) Uninstall() error {
	switch m.GOOS {
	case "darwin":
		return m.uninstallLaunchd()
	case "linux":
		return m.uninstallSystemd()
	default:
		return ErrUnsupported
	}
}

// Status reports whether the service is installed and loaded.
func (m *Manager) Status() (State, error) {
	switch m.GOOS {
	case "darwin":
		return m.statusLaunchd()
	case "linux":
		return m.statusSystemd()
	default:
		return State{}, ErrUnsupported
	}
}

// Path returns the service definition path for the Manager's OS.
func (m *Manager) Path() (string, error) {
	switch m.GOOS {
	case "darwin":
		return m.plistPath(), nil
	case "linux":
		return m.unitPath(), nil
	default:
		return "", ErrUnsupported
	}
}

func (m *Manager) run(name string, args ...string) error {
	out, err := m.Run(name, args...)
	if err != nil {
		msg := strings.TrimSpace(string(out))
		if msg != "" {
			return fmt.Errorf("%s %s: %w: %s", name, strings.Join(args, " "), err, msg)
		}
		return fmt.Errorf("%s %s: %w", name, strings.Join(args, " "), err)
	}
	return nil
}

// warnIfRunning warns about a live daemon the service did not start.
// serviceActive tells the service's own daemon apart, since the socket probe
// cannot.
func (m *Manager) warnIfRunning(serviceActive func() bool) {
	if m.Probe == nil || !m.Probe() || serviceActive() {
		return
	}
	_, _ = fmt.Fprintln(m.Out, "Warning: a daemon is already running outside the service. The service instance will keep retrying and take over once it stops; run 'sakusen daemon stop'.")
}

func writeFile(path, content string) error {
	if err := os.MkdirAll(filepath.Dir(path), 0755); err != nil {
		return err
	}
	return os.WriteFile(path, []byte(content), 0644)
}

func fileExists(path string) bool {
	_, err := os.Stat(path)
	return err == nil
}

// removeFile removes path, reporting whether a file was there.
func removeFile(path string) (bool, error) {
	err := os.Remove(path)
	if errors.Is(err, os.ErrNotExist) {
		return false, nil
	}
	return err == nil, err
}
