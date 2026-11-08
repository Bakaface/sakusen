package tui

import (
	"errors"
	"strings"
	"testing"

	"github.com/Bakaface/sakusen/internal/daemon"
	tea "github.com/charmbracelet/bubbletea"
	"github.com/charmbracelet/lipgloss"
)

func pressRune(t *testing.T, m Model, r rune) (Model, tea.Cmd) {
	t.Helper()
	result, cmd := m.Update(tea.KeyMsg{Type: tea.KeyRunes, Runes: []rune{r}})
	return result.(Model), cmd
}

func workflowTestModel(t *testing.T, workflow string, svc *fakeTaskService) Model {
	t.Helper()
	m := Model{keys: newKeyMap(), list: newListView(false, ""), view: viewTaskInfo, client: svc}
	m.taskInfo.task = &daemon.TaskInfo{ID: 12, Title: "t", Status: "pending", Workflow: workflow}
	m.list.SetTasks([]daemon.TaskInfo{*m.taskInfo.task})
	m.artifactView.SetSize(120, 30)
	return m
}

func TestChordOpenWorkflow_ShowsStoredYAML(t *testing.T) {
	for name, start := range map[string]view{"list": viewList, "task info": viewTaskInfo} {
		t.Run(name, func(t *testing.T) {
			svc := &fakeTaskService{getDynamicWorkflow: func(id int64) (string, error) {
				if id != 12 {
					t.Errorf("task id = %d", id)
				}
				return "steps:\n  - name: one\n", nil
			}}
			m := workflowTestModel(t, "dynamic:12", svc)
			m.view = start
			m.artifactView.editable = true

			m, _ = pressRune(t, m, 'o')
			m, cmd := pressRune(t, m, 'w')
			if cmd == nil {
				t.Fatal("no load command")
			}
			result, _ := m.Update(cmd())
			m = result.(Model)

			if m.view != viewArtifact || m.artifactView.editable || m.artifactView.taskID != 12 {
				t.Errorf("view = %v editable = %v task = %d", m.view, m.artifactView.editable, m.artifactView.taskID)
			}
			rendered := m.artifactView.View()
			if !strings.Contains(rendered, "Workflow YAML: dynamic:12") || !strings.Contains(rendered, "name: one") {
				t.Errorf("view:\n%s", rendered)
			}
		})
	}
}

func TestChordOpenWorkflow_LoadFailure(t *testing.T) {
	loadErr := errors.New("boom")
	svc := &fakeTaskService{getDynamicWorkflow: func(int64) (string, error) { return "", loadErr }}
	m := workflowTestModel(t, "dynamic:12", svc)

	m, _ = pressRune(t, m, 'o')
	m, cmd := pressRune(t, m, 'w')
	if cmd == nil {
		t.Fatal("no load command")
	}
	result, _ := m.Update(cmd())
	m = result.(Model)

	if !errors.Is(m.err, loadErr) || m.view != viewTaskInfo {
		t.Errorf("err = %v, view = %v", m.err, m.view)
	}
}

func TestChordOpenWorkflow_NamedTask(t *testing.T) {
	m := workflowTestModel(t, "named", &fakeTaskService{})

	m, _ = pressRune(t, m, 'o')
	m, cmd := pressRune(t, m, 'w')

	if cmd != nil || m.statusMessage != "task has no dynamic workflow" {
		t.Errorf("cmd = %v, status = %q", cmd != nil, m.statusMessage)
	}
}

func TestArtifactView_StepContextHeadingRestored(t *testing.T) {
	var v artifactViewState
	v.SetSize(80, 24)
	v.SetYAML("dynamic:1", "x")
	v.SetContent("plan", "body")
	if view := v.View(); !strings.Contains(view, "Step Context: plan") || strings.Contains(view, "Workflow YAML") {
		t.Errorf("view:\n%s", view)
	}
}

func TestArtifactView_WorkflowYAMLFitsEveryWidth(t *testing.T) {
	yaml := "steps:\n  - name: one\n    prompt: \"" + strings.Repeat("a long prompt ", 40) + "\"\n"
	for _, width := range []int{50, 120, 200} {
		var v artifactViewState
		v.SetSize(width, 30)
		v.SetYAML("dynamic:99", yaml)

		if view := v.View(); !strings.Contains(view, "Workflow YAML: dynamic:99") {
			t.Errorf("width %d: heading missing:\n%s", width, view)
		}
		for i, line := range strings.Split(v.viewport.View(), "\n") {
			if w := lipgloss.Width(line); w > v.viewport.Width {
				t.Errorf("width %d line %d: %d > %d", width, i, w, v.viewport.Width)
			}
		}
	}
}

func TestTaskInfo_ShowsDynamicWorkflowName(t *testing.T) {
	v := newTaskInfoView()
	v.SetSize(120, 40)
	v.SetTask(&daemon.TaskInfo{ID: 12, Title: "t", Status: "pending", Workflow: "dynamic:12"})
	if view := v.View(); !strings.Contains(view, "dynamic:12") {
		t.Errorf("view:\n%s", view)
	}
}
