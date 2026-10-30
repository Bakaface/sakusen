package main

import (
	"errors"
	"fmt"
	"net"
	"os"
	"time"

	"github.com/Bakaface/sakusen/internal/daemon"
	"github.com/Bakaface/sakusen/internal/service"
	"github.com/spf13/cobra"
)

var daemonCmd = &cobra.Command{
	Use:   "daemon",
	Short: "Manage the Sakusen daemon",
}

var daemonStartCmd = &cobra.Command{
	Use:   "start",
	Short: "Start the daemon",
	Long:  "Start the Sakusen daemon. The process runs in the foreground; run 'sakusen daemon install' to have launchd/systemd supervise and restart it.",
	RunE: func(cmd *cobra.Command, args []string) error {
		return daemon.Start(cfg)
	},
}

var daemonStopCmd = &cobra.Command{
	Use:   "stop",
	Short: "Stop the daemon gracefully",
	RunE: func(cmd *cobra.Command, args []string) error {
		return daemon.Stop(cfg)
	},
}

var daemonStatusCmd = &cobra.Command{
	Use:   "status",
	Short: "Check if daemon is running",
	RunE: func(cmd *cobra.Command, args []string) error {
		running, pid, err := daemon.Status(cfg)
		if err != nil {
			return err
		}
		if running {
			fmt.Printf("Daemon is running (PID: %d)\n", pid)
		} else {
			fmt.Println("Daemon is not running")
		}
		printServiceStatus()
		return nil
	},
}

var daemonInstallCmd = &cobra.Command{
	Use:   "install",
	Short: "Install and start the daemon as a user service (launchd/systemd)",
	Long: `Install the daemon as a user service that starts at login and restarts when it dies:
a LaunchAgent on macOS, a systemd --user unit on Linux. PATH, HOME and XDG_CONFIG_HOME
are captured from this shell; re-run install after changing PATH. Secrets are not
captured; see "Running supervised" in the README.`,
	RunE: func(cmd *cobra.Command, args []string) error {
		// Symlinks are kept so an upgrade behind ~/bin/sakusen or a Homebrew
		// shim is picked up without reinstalling.
		exe, err := os.Executable()
		if err != nil {
			return fmt.Errorf("locate sakusen executable: %w", err)
		}
		m, err := newServiceManager(cmd)
		if err != nil {
			return err
		}
		spec, err := service.NewSpec(exe, cfg.DaemonLogPath, os.Getenv, m.Home)
		if err != nil {
			return err
		}
		if err := m.Install(spec); err != nil {
			return err
		}
		path, _ := m.Path()
		out := cmd.OutOrStdout()
		_, _ = fmt.Fprintf(out, "Installed %s\n", path)
		_, _ = fmt.Fprintf(out, "Logs: %s\n", spec.LogPath)
		_, _ = fmt.Fprintln(out, "Secrets are not captured; agents must get them from your environment (see \"Running supervised\" in the README).")
		return nil
	},
}

var daemonUninstallCmd = &cobra.Command{
	Use:   "uninstall",
	Short: "Stop the daemon service and remove it",
	RunE: func(cmd *cobra.Command, args []string) error {
		m, err := newServiceManager(cmd)
		if err != nil {
			return err
		}
		return m.Uninstall()
	},
}

func newServiceManager(cmd *cobra.Command) (*service.Manager, error) {
	m, err := service.NewManager(cmd.OutOrStdout())
	if err != nil {
		return nil, err
	}
	m.Probe = func() bool {
		conn, err := net.DialTimeout("unix", cfg.SocketPath, time.Second)
		if err != nil {
			return false
		}
		_ = conn.Close()
		return true
	}
	return m, nil
}

// printServiceStatus never fails: a launchctl/systemctl hiccup must not make
// `daemon status` exit non-zero.
func printServiceStatus() {
	var st service.State
	m, err := service.NewManager(os.Stdout)
	if err == nil {
		st, err = m.Status()
	}
	if line := formatServiceStatus(st, err); line != "" {
		fmt.Println(line)
	}
}

// formatServiceStatus renders the `daemon status` service line; empty on an
// unsupported OS.
func formatServiceStatus(st service.State, err error) string {
	switch {
	case errors.Is(err, service.ErrUnsupported):
		return ""
	case err != nil:
		return fmt.Sprintf("Service: unknown (%v)", err)
	case !st.Installed && !st.Loaded:
		return "Service: not installed"
	}
	installed, loaded := "installed", "loaded"
	if !st.Installed {
		installed = "file missing"
	}
	if !st.Loaded {
		loaded = "not loaded"
	}
	return fmt.Sprintf("Service: %s %s (%s, %s)", st.Kind, st.Path, installed, loaded)
}
