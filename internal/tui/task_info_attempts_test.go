package tui

import (
	"strings"
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/daemon"
	"github.com/charmbracelet/lipgloss"
)

func TestTaskInfoView_ShowsStepAttempts(t *testing.T) {
	notBefore := time.Now().Add(2 * time.Minute)
	v := newTaskInfoView()
	v.SetSize(100, 50)
	v.SetTask(&daemon.TaskInfo{
		ID:               1,
		Title:            "Retrying task",
		Status:           "pending",
		Workflow:         "implement",
		CurrentStep:      "build",
		NotBefore:        &notBefore,
		StepAttempts:     2,
		LastFailureClass: "transient",
		ErrorMessage:     `transient failure in step "build" (attempt 2/3): EOF; retrying at ` + notBefore.UTC().Format(time.RFC3339),
	})

	output := v.renderMetadata()
	if !strings.Contains(output, "Attempts:") {
		t.Fatal("expected task info to show Attempts label")
	}
	const value = "2 (last: transient)"
	if !strings.Contains(output, value) {
		t.Errorf("expected task info to show %q", value)
	}

	var attemptsLabelW, workflowLabelW int
	for _, line := range strings.Split(output, "\n") {
		if lipgloss.Width(line) > 100 {
			t.Errorf("line exceeds view width: %q", line)
		}
		if idx := strings.Index(line, value); strings.Contains(line, "Attempts:") && idx >= 0 {
			attemptsLabelW = lipgloss.Width(line[:idx])
		}
		if idx := strings.Index(line, "implement"); strings.Contains(line, "Workflow:") && idx >= 0 {
			workflowLabelW = lipgloss.Width(line[:idx])
		}
	}
	if attemptsLabelW == 0 || workflowLabelW == 0 {
		t.Fatalf("failed to locate Attempts/Workflow lines (attempts=%d workflow=%d)", attemptsLabelW, workflowLabelW)
	}
	if attemptsLabelW != workflowLabelW {
		t.Errorf("Attempts label width %d != Workflow label width %d — values misaligned", attemptsLabelW, workflowLabelW)
	}
}

func TestTaskInfoView_AttemptsWithoutClass(t *testing.T) {
	v := newTaskInfoView()
	v.SetSize(100, 50)
	v.SetTask(&daemon.TaskInfo{ID: 1, Title: "Retrying task", Status: "pending", StepAttempts: 1})

	output := v.renderMetadata()
	if !strings.Contains(output, "Attempts:") {
		t.Fatal("expected task info to show Attempts label")
	}
	if strings.Contains(output, "(last:") {
		t.Error("empty failure class must not render a (last: ) suffix")
	}
}

func TestTaskInfoView_NoAttemptsOmitsLine(t *testing.T) {
	v := newTaskInfoView()
	v.SetSize(100, 50)
	v.SetTask(&daemon.TaskInfo{ID: 1, Title: "Plain task", Status: "pending"})

	if strings.Contains(v.renderMetadata(), "Attempts:") {
		t.Error("task with no retries must not render an Attempts line")
	}
}

func TestTaskInfoView_AttemptsUniformWidth(t *testing.T) {
	notBefore := time.Now().Add(2 * time.Minute)
	v := newTaskInfoView()
	v.SetSize(100, 50)
	v.SetTask(&daemon.TaskInfo{
		ID:               1,
		Title:            "Retrying task",
		Status:           "pending",
		Workflow:         "implement",
		CurrentStep:      "build",
		NotBefore:        &notBefore,
		StepAttempts:     2,
		LastFailureClass: "transient",
		ErrorMessage:     `transient failure in step "build" (attempt 2/3): EOF; retrying at ` + notBefore.UTC().Format(time.RFC3339),
	})

	output := v.viewport.View()
	if !strings.Contains(output, "Attempts:") || !strings.Contains(output, "2 (last: transient)") {
		t.Fatal("expected padded output to show the Attempts line")
	}

	lines := strings.Split(output, "\n")
	widths := make([]int, len(lines))
	for i, line := range lines {
		widths[i] = lipgloss.Width(line)
	}
	for i, w := range widths {
		if w != widths[0] || w > 100 {
			t.Fatalf("non-uniform or oversized line %d (width %d, first %d, limit 100); widths=%v", i, w, widths[0], widths)
		}
	}
}
