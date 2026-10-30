package main

import (
	"errors"
	"fmt"
	"testing"

	"github.com/Bakaface/sakusen/internal/service"
)

func TestFormatServiceStatus(t *testing.T) {
	const p = "/h/Library/LaunchAgents/x.plist"
	tests := []struct {
		name string
		st   service.State
		err  error
		want string
	}{
		{"unsupported prints nothing", service.State{}, fmt.Errorf("wrap: %w", service.ErrUnsupported), ""},
		{"error", service.State{}, errors.New("boom"), "Service: unknown (boom)"},
		{"not installed", service.State{Kind: "launchd", Path: p}, nil, "Service: not installed"},
		{"installed and loaded", service.State{Kind: "launchd", Path: p, Installed: true, Loaded: true}, nil, "Service: launchd " + p + " (installed, loaded)"},
		{"installed not loaded", service.State{Kind: "systemd", Path: p, Installed: true}, nil, "Service: systemd " + p + " (installed, not loaded)"},
		{"loaded file missing", service.State{Kind: "launchd", Path: p, Loaded: true}, nil, "Service: launchd " + p + " (file missing, loaded)"},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			if got := formatServiceStatus(tt.st, tt.err); got != tt.want {
				t.Errorf("got %q, want %q", got, tt.want)
			}
		})
	}
}
