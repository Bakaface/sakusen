package service

import (
	"bytes"
	"errors"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
)

// fakeRunner records commands and fails those whose joined form is in fail.
type fakeRunner struct {
	calls []string
	fail  map[string][]byte
}

func (f *fakeRunner) run(name string, args ...string) ([]byte, error) {
	cmd := strings.Join(append([]string{name}, args...), " ")
	f.calls = append(f.calls, cmd)
	if out, ok := f.fail[cmd]; ok {
		return out, errors.New("exit status 1")
	}
	return nil, nil
}

func newTestManager(t *testing.T, goos string, fail map[string][]byte) (*Manager, *fakeRunner, *bytes.Buffer) {
	t.Helper()
	dir := t.TempDir()
	r := &fakeRunner{fail: fail}
	out := &bytes.Buffer{}
	return &Manager{
		GOOS:       goos,
		UID:        501,
		Home:       filepath.Join(dir, "home"),
		ConfigHome: filepath.Join(dir, "home", ".config"),
		Run:        r.run,
		Out:        out,
	}, r, out
}

func specIn(m *Manager) Spec {
	s := testSpec()
	s.LogPath = filepath.Join(m.Home, ".config", "sakusen", "daemon.log")
	return s
}

const (
	lcTarget = "gui/501/" + Label
	lcPrint  = "launchctl print " + lcTarget
)

func TestNewSpec(t *testing.T) {
	env := map[string]string{"PATH": "/usr/bin", "OPENAI_API_KEY": "secret"}
	getenv := func(k string) string { return env[k] }

	spec, err := NewSpec("/usr/local/bin/sakusen", "/h/.config/sakusen/daemon.log", getenv, "/h")
	if err != nil {
		t.Fatal(err)
	}
	want := []EnvVar{{"PATH", "/usr/bin"}, {"HOME", "/h"}}
	if !reflect.DeepEqual(spec.Env, want) {
		t.Errorf("env = %v, want %v", spec.Env, want)
	}
	if spec.WorkingDir != "/h" {
		t.Errorf("working dir = %q", spec.WorkingDir)
	}

	env["XDG_CONFIG_HOME"] = "/x"
	spec, _ = NewSpec("/usr/local/bin/sakusen", "/x/sakusen/daemon.log", getenv, "/h")
	if got := spec.Env[len(spec.Env)-1]; got != (EnvVar{"XDG_CONFIG_HOME", "/x"}) {
		t.Errorf("XDG_CONFIG_HOME not captured: %v", spec.Env)
	}

	if _, err := NewSpec("/var/folders/x/go-build123/b001/exe/sakusen", "/l", getenv, "/h"); err == nil {
		t.Error("expected error for go run binary")
	}
	env["PATH"] = ""
	if _, err := NewSpec("/usr/local/bin/sakusen", "/l", getenv, "/h"); err == nil {
		t.Error("expected error for empty PATH")
	}
}

func TestLaunchdInstallFresh(t *testing.T) {
	m, r, _ := newTestManager(t, "darwin", map[string][]byte{lcPrint: []byte("not found")})
	spec := specIn(m)
	if err := m.Install(spec); err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(m.Home, "Library", "LaunchAgents", "com.bakaface.sakusen.daemon.plist")
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("plist not written: %v", err)
	}
	if string(data) != LaunchdPlist(spec) {
		t.Error("plist content mismatch")
	}
	if _, err := os.Stat(filepath.Dir(spec.LogPath)); err != nil {
		t.Errorf("log dir not created: %v", err)
	}
	want := []string{lcPrint, "launchctl enable " + lcTarget, "launchctl bootstrap gui/501 " + path}
	if !reflect.DeepEqual(r.calls, want) {
		t.Errorf("calls = %q, want %q", r.calls, want)
	}
}

func TestLaunchdReinstallBootsOutFirst(t *testing.T) {
	m, r, _ := newTestManager(t, "darwin", nil)
	if err := m.Install(specIn(m)); err != nil {
		t.Fatal(err)
	}
	path := m.plistPath()
	want := []string{lcPrint, "launchctl bootout " + lcTarget, "launchctl enable " + lcTarget, "launchctl bootstrap gui/501 " + path}
	if !reflect.DeepEqual(r.calls, want) {
		t.Errorf("calls = %q, want %q", r.calls, want)
	}
}

func TestLaunchdBootstrapFailureIncludesOutput(t *testing.T) {
	m, _, _ := newTestManager(t, "darwin", nil)
	m.Run = (&fakeRunner{fail: map[string][]byte{
		lcPrint: nil,
		"launchctl bootstrap gui/501 " + m.plistPath(): []byte("Bootstrap failed: 5: Input/output error"),
	}}).run
	err := m.Install(specIn(m))
	if err == nil || !strings.Contains(err.Error(), "Input/output error") {
		t.Fatalf("err = %v, want bootstrap output", err)
	}
}

func TestLaunchdUninstall(t *testing.T) {
	m, r, _ := newTestManager(t, "darwin", nil)
	path := m.plistPath()
	if err := writeFile(path, "x"); err != nil {
		t.Fatal(err)
	}
	if err := m.Uninstall(); err != nil {
		t.Fatal(err)
	}
	want := []string{lcPrint, "launchctl bootout " + lcTarget}
	if !reflect.DeepEqual(r.calls, want) {
		t.Errorf("calls = %q, want %q", r.calls, want)
	}
	if fileExists(path) {
		t.Error("plist not removed")
	}
}

func TestLaunchdUninstallNotInstalled(t *testing.T) {
	m, r, out := newTestManager(t, "darwin", map[string][]byte{lcPrint: nil})
	if err := m.Uninstall(); err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(r.calls, []string{lcPrint}) {
		t.Errorf("calls = %q", r.calls)
	}
	if !strings.Contains(out.String(), "not installed") {
		t.Errorf("output = %q", out.String())
	}
}

func TestLaunchdStatus(t *testing.T) {
	m, _, _ := newTestManager(t, "darwin", map[string][]byte{lcPrint: nil})
	st, err := m.Status()
	if err != nil {
		t.Fatal(err)
	}
	if st.Kind != "launchd" || st.Installed || st.Loaded {
		t.Errorf("state = %+v", st)
	}

	m.Run = (&fakeRunner{}).run
	if err := writeFile(m.plistPath(), "x"); err != nil {
		t.Fatal(err)
	}
	st, _ = m.Status()
	if !st.Installed || !st.Loaded || st.Path != m.plistPath() {
		t.Errorf("state = %+v", st)
	}
}

func TestSystemdInstall(t *testing.T) {
	m, r, _ := newTestManager(t, "linux", nil)
	spec := specIn(m)
	if err := m.Install(spec); err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(m.ConfigHome, "systemd", "user", "sakusen.service")
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("unit not written: %v", err)
	}
	if string(data) != SystemdUnit(spec) {
		t.Error("unit content mismatch")
	}
	want := []string{
		"systemctl --user daemon-reload",
		"systemctl --user enable sakusen.service",
		"systemctl --user restart sakusen.service",
	}
	if !reflect.DeepEqual(r.calls, want) {
		t.Errorf("calls = %q, want %q", r.calls, want)
	}
}

func TestSystemdUninstall(t *testing.T) {
	m, r, _ := newTestManager(t, "linux", nil)
	if err := writeFile(m.unitPath(), "x"); err != nil {
		t.Fatal(err)
	}
	if err := m.Uninstall(); err != nil {
		t.Fatal(err)
	}
	want := []string{"systemctl --user disable --now sakusen.service", "systemctl --user daemon-reload"}
	if !reflect.DeepEqual(r.calls, want) {
		t.Errorf("calls = %q, want %q", r.calls, want)
	}
	if fileExists(m.unitPath()) {
		t.Error("unit not removed")
	}
}

func TestSystemdUninstallNotInstalled(t *testing.T) {
	m, r, out := newTestManager(t, "linux", nil)
	if err := m.Uninstall(); err != nil {
		t.Fatal(err)
	}
	if len(r.calls) != 0 {
		t.Errorf("calls = %q, want none", r.calls)
	}
	if !strings.Contains(out.String(), "not installed") {
		t.Errorf("output = %q", out.String())
	}
}

func TestSystemdStatus(t *testing.T) {
	m, _, _ := newTestManager(t, "linux", map[string][]byte{"systemctl --user is-active --quiet sakusen.service": nil})
	if err := writeFile(m.unitPath(), "x"); err != nil {
		t.Fatal(err)
	}
	st, err := m.Status()
	if err != nil {
		t.Fatal(err)
	}
	if st.Kind != "systemd" || !st.Installed || st.Loaded {
		t.Errorf("state = %+v", st)
	}
}

func TestUnsupportedOS(t *testing.T) {
	m, r, _ := newTestManager(t, "windows", nil)
	if err := m.Install(specIn(m)); !errors.Is(err, ErrUnsupported) {
		t.Errorf("Install err = %v", err)
	}
	if err := m.Uninstall(); !errors.Is(err, ErrUnsupported) {
		t.Errorf("Uninstall err = %v", err)
	}
	if _, err := m.Status(); !errors.Is(err, ErrUnsupported) {
		t.Errorf("Status err = %v", err)
	}
	if len(r.calls) != 0 {
		t.Errorf("calls = %q", r.calls)
	}
}

const (
	scActive = "systemctl --user is-active --quiet sakusen.service"
	probed   = "<probe>"
)

// recordProbe makes m.Probe report running and log its position in r.calls.
func recordProbe(m *Manager, r *fakeRunner, running bool) {
	m.Probe = func() bool {
		r.calls = append(r.calls, probed)
		return running
	}
}

func TestInstallWarning(t *testing.T) {
	tests := []struct {
		name     string
		goos     string
		fail     func(m *Manager) map[string][]byte
		probe    *bool
		want     func(m *Manager) []string
		wantWarn bool
	}{
		{
			name:  "darwin manual daemon warns before bootstrap",
			goos:  "darwin",
			fail:  func(*Manager) map[string][]byte { return map[string][]byte{lcPrint: nil} },
			probe: ptr(true),
			want: func(m *Manager) []string {
				return []string{lcPrint, "launchctl enable " + lcTarget, probed, "launchctl bootstrap gui/501 " + m.plistPath()}
			},
			wantWarn: true,
		},
		{
			name:  "darwin no daemon",
			goos:  "darwin",
			fail:  func(*Manager) map[string][]byte { return map[string][]byte{lcPrint: nil} },
			probe: ptr(false),
			want: func(m *Manager) []string {
				return []string{lcPrint, "launchctl enable " + lcTarget, probed, "launchctl bootstrap gui/501 " + m.plistPath()}
			},
		},
		{
			name: "darwin nil probe",
			goos: "darwin",
			fail: func(*Manager) map[string][]byte { return map[string][]byte{lcPrint: nil} },
			want: func(m *Manager) []string {
				return []string{lcPrint, "launchctl enable " + lcTarget, "launchctl bootstrap gui/501 " + m.plistPath()}
			},
		},
		{
			name:  "darwin reinstall: the live daemon is the service's own",
			goos:  "darwin",
			fail:  func(*Manager) map[string][]byte { return nil },
			probe: ptr(true),
			want: func(m *Manager) []string {
				return []string{lcPrint, "launchctl bootout " + lcTarget, "launchctl enable " + lcTarget, probed, "launchctl bootstrap gui/501 " + m.plistPath()}
			},
		},
		{
			name:  "linux manual daemon warns before restart",
			goos:  "linux",
			fail:  func(*Manager) map[string][]byte { return map[string][]byte{scActive: nil} },
			probe: ptr(true),
			want: func(*Manager) []string {
				return []string{"systemctl --user daemon-reload", "systemctl --user enable sakusen.service", probed, scActive, "systemctl --user restart sakusen.service"}
			},
			wantWarn: true,
		},
		{
			name:  "linux no daemon",
			goos:  "linux",
			fail:  func(*Manager) map[string][]byte { return nil },
			probe: ptr(false),
			want: func(*Manager) []string {
				return []string{"systemctl --user daemon-reload", "systemctl --user enable sakusen.service", probed, "systemctl --user restart sakusen.service"}
			},
		},
		{
			name:  "linux reinstall: the live daemon is the service's own",
			goos:  "linux",
			fail:  func(*Manager) map[string][]byte { return nil },
			probe: ptr(true),
			want: func(*Manager) []string {
				return []string{"systemctl --user daemon-reload", "systemctl --user enable sakusen.service", probed, scActive, "systemctl --user restart sakusen.service"}
			},
		},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			m, r, out := newTestManager(t, tt.goos, nil)
			r.fail = tt.fail(m)
			if tt.probe != nil {
				recordProbe(m, r, *tt.probe)
			}
			if err := m.Install(specIn(m)); err != nil {
				t.Fatal(err)
			}
			if want := tt.want(m); !reflect.DeepEqual(r.calls, want) {
				t.Errorf("calls = %q, want %q", r.calls, want)
			}
			if got := strings.Contains(out.String(), "already running"); got != tt.wantWarn {
				t.Errorf("warned = %v, want %v (output %q)", got, tt.wantWarn, out.String())
			}
		})
	}
}

func ptr[T any](v T) *T { return &v }

func TestInstallStopsAtFailingCommand(t *testing.T) {
	tests := []struct {
		name    string
		goos    string
		loaded  bool
		failing string
	}{
		{"darwin reinstall bootout", "darwin", true, "launchctl bootout " + lcTarget},
		{"darwin enable", "darwin", false, "launchctl enable " + lcTarget},
		{"linux daemon-reload", "linux", false, "systemctl --user daemon-reload"},
		{"linux enable", "linux", false, "systemctl --user enable sakusen.service"},
		{"linux restart", "linux", false, "systemctl --user restart sakusen.service"},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			fail := map[string][]byte{tt.failing: []byte("boom output")}
			if tt.goos == "darwin" && !tt.loaded {
				fail[lcPrint] = nil
			}
			m, r, _ := newTestManager(t, tt.goos, fail)
			err := m.Install(specIn(m))
			if err == nil || !strings.Contains(err.Error(), "boom output") {
				t.Fatalf("err = %v, want the failing command's output", err)
			}
			if last := r.calls[len(r.calls)-1]; last != tt.failing {
				t.Errorf("ran %q after failing %q (calls %q)", last, tt.failing, r.calls)
			}
		})
	}
}

func TestUninstallFailureKeepsDefinition(t *testing.T) {
	tests := []struct {
		name    string
		goos    string
		failing string
		path    func(m *Manager) string
	}{
		{"darwin bootout", "darwin", "launchctl bootout " + lcTarget, (*Manager).plistPath},
		{"linux disable", "linux", "systemctl --user disable --now sakusen.service", (*Manager).unitPath},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			m, r, _ := newTestManager(t, tt.goos, map[string][]byte{tt.failing: []byte("boom output")})
			if err := writeFile(tt.path(m), "x"); err != nil {
				t.Fatal(err)
			}
			err := m.Uninstall()
			if err == nil || !strings.Contains(err.Error(), "boom output") {
				t.Fatalf("err = %v, want the failing command's output", err)
			}
			if !fileExists(tt.path(m)) {
				t.Error("definition removed although the service is still loaded")
			}
			if last := r.calls[len(r.calls)-1]; last != tt.failing {
				t.Errorf("ran %q after failing %q", last, tt.failing)
			}
		})
	}
}

func TestLaunchdUninstallPartialStates(t *testing.T) {
	t.Run("plist present, job not loaded", func(t *testing.T) {
		m, r, out := newTestManager(t, "darwin", map[string][]byte{lcPrint: nil})
		if err := writeFile(m.plistPath(), "x"); err != nil {
			t.Fatal(err)
		}
		if err := m.Uninstall(); err != nil {
			t.Fatal(err)
		}
		if !reflect.DeepEqual(r.calls, []string{lcPrint}) {
			t.Errorf("calls = %q", r.calls)
		}
		if fileExists(m.plistPath()) {
			t.Error("plist not removed")
		}
		if strings.Contains(out.String(), "not installed") {
			t.Errorf("output = %q", out.String())
		}
	})
	t.Run("job loaded, plist missing", func(t *testing.T) {
		m, r, _ := newTestManager(t, "darwin", nil)
		if err := m.Uninstall(); err != nil {
			t.Fatal(err)
		}
		want := []string{lcPrint, "launchctl bootout " + lcTarget}
		if !reflect.DeepEqual(r.calls, want) {
			t.Errorf("calls = %q, want %q", r.calls, want)
		}
	})
}
