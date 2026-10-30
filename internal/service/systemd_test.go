package service

import (
	"strings"
	"testing"
)

func TestSystemdUnit(t *testing.T) {
	out := SystemdUnit(testSpec())
	for _, want := range []string{
		"\nType=simple\n",
		"\nExecStart=\"/Users/me/bin/sakusen\" daemon start\n",
		"\nWorkingDirectory=/Users/me\n",
		"\nEnvironment=\"PATH=/usr/bin:/bin\"\n",
		"\nEnvironment=\"HOME=/Users/me\"\n",
		"\nRestart=always\n",
		"\nRestartSec=10\n",
		"\nKillMode=process\n",
		"\nTimeoutStopSec=60\n",
		"\nStandardOutput=append:/Users/me/.config/sakusen/daemon.log\n",
		"\nStandardError=append:/Users/me/.config/sakusen/daemon.log\n",
		"\nWantedBy=default.target\n",
	} {
		if !strings.Contains(out, want) {
			t.Errorf("unit missing %q\n%s", want, out)
		}
	}
	if SystemdUnit(testSpec()) != out {
		t.Error("unit generation is not deterministic")
	}
}

func TestSystemdUnitEscapes(t *testing.T) {
	spec := testSpec()
	spec.Executable = `/opt/my apps/a"b\c%d/sakusen`
	spec.WorkingDir = "/home/100%"
	spec.Env = []EnvVar{{"PATH", `/a%b:/q"x\y`}}
	spec.LogPath = "/logs/100%/daemon.log"
	out := SystemdUnit(spec)
	for _, want := range []string{
		"\nExecStart=\"/opt/my apps/a\\\"b\\\\c%%d/sakusen\" daemon start\n",
		"\nWorkingDirectory=/home/100%%\n",
		"\nEnvironment=\"PATH=/a%%b:/q\\\"x\\\\y\"\n",
		"\nStandardOutput=append:/logs/100%%/daemon.log\n",
	} {
		if !strings.Contains(out, want) {
			t.Errorf("unit missing %q\n%s", want, out)
		}
	}
}
