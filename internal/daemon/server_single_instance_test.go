package daemon

import (
	"errors"
	"net"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/db"
)

// shortSocketDir returns a /tmp dir short enough for the 104-byte unix socket
// path limit on macOS.
func shortSocketDir(t *testing.T) string {
	t.Helper()
	dir, err := os.MkdirTemp("/tmp", "s")
	if err != nil {
		t.Fatalf("mkdir temp: %v", err)
	}
	t.Cleanup(func() { _ = os.RemoveAll(dir) })
	return dir
}

func singleInstanceConfig(dir string) *config.Config {
	return &config.Config{
		SocketPath:   filepath.Join(dir, "daemon.sock"),
		PidFile:      filepath.Join(dir, "daemon.pid"),
		DatabasePath: filepath.Join(dir, "tasks.db"),
		PollInterval: 50 * time.Millisecond,
	}
}

func TestStartRefusesWhenSocketIsLive(t *testing.T) {
	dir := shortSocketDir(t)
	cfg := singleInstanceConfig(dir)

	ln, err := net.Listen("unix", cfg.SocketPath)
	if err != nil {
		t.Fatalf("listen: %v", err)
	}
	defer ln.Close()
	if err := os.WriteFile(cfg.PidFile, []byte("424242"), 0644); err != nil {
		t.Fatal(err)
	}

	database, err := db.Open(cfg.DatabasePath)
	if err != nil {
		t.Fatalf("open db: %v", err)
	}
	defer database.Close()

	startDone := make(chan error, 1)
	go func() { startDone <- NewServer(cfg, database).Start() }()
	select {
	case err = <-startDone:
	case <-time.After(5 * time.Second):
		t.Fatal("Start did not return while another daemon holds the socket")
	}

	if !errors.Is(err, ErrAlreadyRunning) {
		t.Fatalf("Start err = %v, want ErrAlreadyRunning", err)
	}
	if !strings.Contains(err.Error(), "424242") {
		t.Errorf("error %q does not name the running PID", err)
	}
	if data, _ := os.ReadFile(cfg.PidFile); string(data) != "424242" {
		t.Errorf("pid file overwritten: %q", data)
	}
	conn, err := net.Dial("unix", cfg.SocketPath)
	if err != nil {
		t.Fatalf("live socket no longer accepts connections: %v", err)
	}
	_ = conn.Close()
}

func TestClaimSocketRemovesStaleSocket(t *testing.T) {
	dir := shortSocketDir(t)
	cfg := singleInstanceConfig(dir)
	leaveStaleSocket(t, cfg.SocketPath)

	if err := claimSocket(cfg.SocketPath, cfg.PidFile); err != nil {
		t.Fatalf("claimSocket: %v", err)
	}
	if _, err := os.Stat(cfg.SocketPath); !os.IsNotExist(err) {
		t.Errorf("stale socket not removed (stat err: %v)", err)
	}
}

func TestClaimSocketNoSocket(t *testing.T) {
	cfg := singleInstanceConfig(shortSocketDir(t))
	if err := claimSocket(cfg.SocketPath, cfg.PidFile); err != nil {
		t.Fatalf("claimSocket: %v", err)
	}
}

func TestClaimSocketRemovesNonSocket(t *testing.T) {
	for name, mk := range map[string]func(string) error{
		"regular file": func(p string) error { return os.WriteFile(p, nil, 0644) },
		"directory":    func(p string) error { return os.Mkdir(p, 0755) },
	} {
		t.Run(name, func(t *testing.T) {
			cfg := singleInstanceConfig(shortSocketDir(t))
			if err := mk(cfg.SocketPath); err != nil {
				t.Fatal(err)
			}
			if err := claimSocket(cfg.SocketPath, cfg.PidFile); err != nil {
				t.Fatalf("claimSocket: %v", err)
			}
			if _, err := os.Stat(cfg.SocketPath); !os.IsNotExist(err) {
				t.Errorf("non-socket not removed (stat err: %v)", err)
			}
		})
	}
}

func TestClaimSocketUnknownErrorKeepsSocket(t *testing.T) {
	if os.Geteuid() == 0 {
		t.Skip("root bypasses directory permissions")
	}
	sub := filepath.Join(shortSocketDir(t), "d")
	if err := os.Mkdir(sub, 0755); err != nil {
		t.Fatal(err)
	}
	sock := filepath.Join(sub, "daemon.sock")
	leaveStaleSocket(t, sock)
	if err := os.Chmod(sub, 0600); err != nil {
		t.Fatal(err)
	}
	err := claimSocket(sock, filepath.Join(sub, "daemon.pid"))
	if err := os.Chmod(sub, 0755); err != nil {
		t.Fatal(err)
	}
	if err == nil || errors.Is(err, ErrAlreadyRunning) {
		t.Fatalf("claimSocket err = %v, want a probe error", err)
	}
	if _, err := os.Stat(sock); err != nil {
		t.Errorf("socket removed after a probe error: %v", err)
	}
}

func TestPackageStartRefusesBeforeOpeningDatabase(t *testing.T) {
	cfg := singleInstanceConfig(shortSocketDir(t))
	ln, err := net.Listen("unix", cfg.SocketPath)
	if err != nil {
		t.Fatalf("listen: %v", err)
	}
	defer ln.Close()

	if err := Start(cfg); !errors.Is(err, ErrAlreadyRunning) {
		t.Fatalf("Start err = %v, want ErrAlreadyRunning", err)
	}
	if _, err := os.Stat(cfg.DatabasePath); !os.IsNotExist(err) {
		t.Errorf("database opened by a refused start (stat err: %v)", err)
	}
}

func TestStartRecoversFromStaleSocketAndPidFile(t *testing.T) {
	dir := shortSocketDir(t)
	cfg := singleInstanceConfig(dir)
	leaveStaleSocket(t, cfg.SocketPath)
	if err := os.WriteFile(cfg.PidFile, []byte("not-a-pid"), 0644); err != nil {
		t.Fatal(err)
	}

	database, err := db.Open(cfg.DatabasePath)
	if err != nil {
		t.Fatalf("open db: %v", err)
	}
	// No defer database.Close() — shutdown() owns closing it.

	startDone := make(chan error, 1)
	go func() { startDone <- NewServer(cfg, database).Start() }()

	var conn net.Conn
	deadline := time.Now().Add(5 * time.Second)
	for {
		if conn, err = net.Dial("unix", cfg.SocketPath); err == nil {
			break
		}
		if time.Now().After(deadline) {
			t.Fatalf("daemon never came up: %v", err)
		}
		time.Sleep(10 * time.Millisecond)
	}
	defer conn.Close()

	if data, _ := os.ReadFile(cfg.PidFile); string(data) != strconv.Itoa(os.Getpid()) {
		t.Errorf("pid file = %q, want %d", data, os.Getpid())
	}

	msg, _ := NewMessage(MsgShutdown, nil)
	data, _ := EncodeMessage(msg)
	if _, err := conn.Write(data); err != nil {
		t.Fatalf("write shutdown message: %v", err)
	}
	select {
	case err := <-startDone:
		if err != nil {
			t.Fatalf("Start returned error: %v", err)
		}
	case <-time.After(10 * time.Second):
		t.Fatal("Start did not return after MsgShutdown")
	}
}

// leaveStaleSocket leaves a socket file at path with nothing listening, as a
// crashed daemon does.
func leaveStaleSocket(t *testing.T, path string) {
	t.Helper()
	ln, err := net.Listen("unix", path)
	if err != nil {
		t.Fatalf("listen: %v", err)
	}
	ln.(*net.UnixListener).SetUnlinkOnClose(false)
	_ = ln.Close()
	if _, err := os.Stat(path); err != nil {
		t.Fatalf("stale socket file missing: %v", err)
	}
}
