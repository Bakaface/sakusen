package config

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// finalizeWarnings returns the merged-phase finalize diagnostics for contents.
func finalizeWarnings(t *testing.T, contents string) []string {
	t.Helper()
	isolateHome(t)
	diags, err := Diagnose(writeTempConfig(t, contents))
	if err != nil {
		t.Fatalf("Diagnose: %v", err)
	}
	var out []string
	for _, d := range diags {
		if strings.Contains(d.Message, "worktree: false") {
			out = append(out, d.Message)
		}
	}
	return out
}

func TestDiagnose_FinalizeWarnings(t *testing.T) {
	tests := []struct {
		name     string
		yaml     string
		wantSubs [][]string // one entry per expected warning, in order
	}{
		{
			name: "workflow pin with workflow merge",
			yaml: `workflows:
  - name: x
    worktree: false
    on_complete: merge
    steps:
      - name: s
        prompt: p
`,
			wantSubs: [][]string{{`workflow "x"`, "worktree: false", "on_complete: merge"}},
		},
		{
			name: "workflow pin with inherited project merge",
			yaml: `on_complete: merge
workflows:
  - name: x
    worktree: false
    steps:
      - name: s
        prompt: p
`,
			wantSubs: [][]string{{`workflow "x"`}},
		},
		{
			name: "workflow pin with commit",
			yaml: `workflows:
  - name: x
    worktree: false
    on_complete: commit
    steps:
      - name: s
        prompt: p
`,
		},
		{
			name: "workflow pin with default on_complete",
			yaml: `workflows:
  - name: x
    worktree: false
    steps:
      - name: s
        prompt: p
`,
		},
		{
			name: "routine pin on unpinned merge workflow",
			yaml: `workflows:
  - name: x
    on_complete: merge
    steps:
      - name: s
        prompt: p
routines:
  - name: r
    workflow: x
    worktree: false
`,
			wantSubs: [][]string{{`routine "r"`, `workflow "x"`, "worktree: false"}},
		},
		{
			name: "routine pin on workflow pinning false itself",
			yaml: `workflows:
  - name: x
    worktree: false
    on_complete: merge
    steps:
      - name: s
        prompt: p
routines:
  - name: r
    workflow: x
    worktree: false
`,
			wantSubs: [][]string{{`workflow "x"`}},
		},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			got := finalizeWarnings(t, tt.yaml)
			if len(got) != len(tt.wantSubs) {
				t.Fatalf("got %d warnings %q, want %d", len(got), got, len(tt.wantSubs))
			}
			for i, subs := range tt.wantSubs {
				for _, sub := range subs {
					if !strings.Contains(got[i], sub) {
						t.Errorf("warning %d = %q, missing %q", i, got[i], sub)
					}
				}
			}
		})
	}
}

func TestDiagnoseFileOnly_NoFinalizeWarning(t *testing.T) {
	isolateHome(t)
	path := writeTempConfig(t, `workflows:
  - name: x
    worktree: false
    on_complete: merge
    steps:
      - name: s
        prompt: p
`)
	diags, err := DiagnoseFileOnly(path)
	if err != nil {
		t.Fatalf("DiagnoseFileOnly: %v", err)
	}
	for _, d := range diags {
		if strings.Contains(d.Message, "worktree: false") {
			t.Fatalf("file-only diagnosis must not emit the finalize warning, got %q", d.Message)
		}
	}
}

func TestDiagnose_FinalizeTemplateVarsValidateCleanly(t *testing.T) {
	isolateHome(t)
	path := writeTempConfig(t, `git:
  verify_command: make test
workflows:
  - name: x
    summarizer_prompt: "{{task.worktree}} {{task.finalize}} {{git.verify_command}} {{git.verify_applies}}"
    steps:
      - name: s
        prompt: "{{task.worktree}} {{task.finalize}} {{git.verify_command}} {{git.verify_applies}}"
`)
	diags, err := Diagnose(path)
	if err != nil {
		t.Fatalf("Diagnose: %v", err)
	}
	if len(diags) != 0 {
		t.Fatalf("expected no diagnostics, got %+v", diags)
	}
}

const globalNoWorktreeMergeYAML = `workflows:
  - name: globalwf
    worktree: false
    on_complete: merge
    steps:
      - name: s
        prompt: p
`

func writeGlobalConfig(t *testing.T, home, contents string) string {
	t.Helper()
	path := filepath.Join(home, ".sakusen.yml")
	if err := os.WriteFile(path, []byte(contents), 0644); err != nil {
		t.Fatalf("write global config: %v", err)
	}
	return path
}

func finalizeMessages(t *testing.T, path string) []string {
	t.Helper()
	diags, err := Diagnose(path)
	if err != nil {
		t.Fatalf("Diagnose: %v", err)
	}
	var out []string
	for _, d := range diags {
		if strings.Contains(d.Message, "worktree: false") {
			out = append(out, d.Message)
		}
	}
	return out
}

func TestDiagnose_FinalizeWarningsSkipGlobalWorkflows(t *testing.T) {
	home := isolateHome(t)
	writeGlobalConfig(t, home, globalNoWorktreeMergeYAML)
	if got := finalizeMessages(t, writeTempConfig(t, "on_complete: commit\n")); len(got) != 0 {
		t.Fatalf("project diagnostics blamed for a global pin: %q", got)
	}
}

func TestDiagnose_FinalizeWarningsOnGlobalFileItself(t *testing.T) {
	home := isolateHome(t)
	path := writeGlobalConfig(t, home, globalNoWorktreeMergeYAML)
	got := finalizeMessages(t, path)
	if len(got) != 1 || !strings.Contains(got[0], `workflow "globalwf"`) {
		t.Fatalf("got %q, want one warning for globalwf", got)
	}
}

func TestDiagnose_FinalizeWarningsProjectRoutineOnGlobalWorkflow(t *testing.T) {
	home := isolateHome(t)
	writeGlobalConfig(t, home, globalNoWorktreeMergeYAML)
	got := finalizeMessages(t, writeTempConfig(t, `workflows:
  - globalwf
routines:
  - name: r
    workflow: globalwf
    worktree: false
`))
	if len(got) != 1 || !strings.Contains(got[0], `routine "r"`) {
		t.Fatalf("got %q, want one routine warning", got)
	}
}
