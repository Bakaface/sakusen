package config

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// matching returns the messages of diags containing substr.
func matching(diags []Diagnostic, substr string) []string {
	var out []string
	for _, d := range diags {
		if strings.Contains(d.Message, substr) {
			out = append(out, d.Message)
		}
	}
	return out
}

func stepRefWarnings(diags []Diagnostic) []string {
	return matching(diags, "names no step or branch")
}

func dropWarnings(diags []Diagnostic) []string {
	return matching(diags, "overlay drops global steps")
}

func diagnoseOK(t *testing.T, path string) []Diagnostic {
	t.Helper()
	diags, err := Diagnose(path)
	if err != nil {
		t.Fatalf("Diagnose: %v", err)
	}
	return diags
}

func TestDiagnose_UnknownStepRef(t *testing.T) {
	isolateHome(t)
	got := stepRefWarnings(diagnoseOK(t, writeTempConfig(t, `
workflows:
  - name: w
    steps:
      - name: s
        prompt: "review {{steps.ghost.context}}"
`)))
	if len(got) != 1 {
		t.Fatalf("got %d warnings %q, want 1", len(got), got)
	}
	for _, want := range []string{`workflow "w"`, `step "s"`, "prompt", "{{steps.ghost.context}}"} {
		if !strings.Contains(got[0], want) {
			t.Errorf("warning %q missing %q", got[0], want)
		}
	}
}

func TestDiagnose_KnownStepRefsDoNotWarn(t *testing.T) {
	isolateHome(t)
	got := stepRefWarnings(diagnoseOK(t, writeTempConfig(t, `
workflows:
  - name: child
    steps:
      - name: c
        prompt: "child"
  - name: w
    steps:
      - name: x
        prompt: "first"
      - name: dims
        parallel:
          branches:
            - name: b1
              prompt: "{{steps.x}}"
            - name: b2
              prompt: "{{steps.x.context}}"
      - name: units
        fanout:
          workflow: child
          nodes:
            - name: api
              input: "api"
      - name: s
        prompt: "{{steps.x.context}} {{steps.x}} {{steps.dims.context}} {{steps.b1.context}} {{steps.api.context}}"
`)))
	if len(got) != 0 {
		t.Fatalf("unexpected warnings: %q", got)
	}
}

func TestDiagnose_UnknownStepRefFields(t *testing.T) {
	isolateHome(t)
	diags := diagnoseOK(t, writeTempConfig(t, `
workflows:
  - name: w
    summarizer_prompt: "{{steps.ghost-a}}"
    steps:
      - name: s
        prompt: "ok"
        summarization_prompt: "{{steps.ghost-b.context}}"
      - name: g
        parallel:
          branches:
            - name: b
              prompt: "{{steps.ghost-c.context}}"
              summarization_prompt: "{{steps.ghost-d.context}}"
      - name: t
        prompt: "{{steps.s.bar}}"
`))
	cases := map[string]string{
		"{{steps.ghost-a}}":         `workflow "w": summarizer_prompt`,
		"{{steps.ghost-b.context}}": `workflow "w": step "s": summarization_prompt`,
		"{{steps.ghost-c.context}}": `workflow "w": step "g": branch "b": prompt`,
		"{{steps.ghost-d.context}}": `workflow "w": step "g": branch "b": summarization_prompt`,
		// A known step with a suffix other than .context still renders "".
		"{{steps.s.bar}}": `workflow "w": step "t": prompt`,
	}
	for ref, where := range cases {
		got := matching(diags, ref)
		if len(got) != 1 || !strings.Contains(got[0], where) {
			t.Errorf("%s: got %q, want one warning containing %q", ref, got, where)
		}
	}
}

func TestDiagnose_UnknownStepRefDedupedPerField(t *testing.T) {
	isolateHome(t)
	got := stepRefWarnings(diagnoseOK(t, writeTempConfig(t, `
workflows:
  - name: w
    steps:
      - name: s
        prompt: "{{steps.ghost.context}} and again {{steps.ghost.context}}"
      - name: t
        prompt: "{{steps.ghost.context}}"
`)))
	if len(got) != 2 || !strings.Contains(got[0], `step "s"`) || !strings.Contains(got[1], `step "t"`) {
		t.Fatalf("got %q, want one warning for step s and one for step t", got)
	}
}

func TestDiagnose_UnknownStepRefInIncludedPrompt(t *testing.T) {
	cfgYAML := `
workflows:
  - name: w
    steps:
      - name: plan
        prompt: "plan"
      - name: s
        prompt: "{{prompt.shared}}"
`
	for _, tc := range []struct {
		name, include string
		want          int
	}{
		{"unknown", "see {{steps.ghost.context}}", 1},
		{"known", "see {{steps.plan.context}}", 0},
	} {
		t.Run(tc.name, func(t *testing.T) {
			isolateHome(t)
			path := writeTempConfig(t, cfgYAML)
			dir := filepath.Join(filepath.Dir(path), ".sakusen", "prompts")
			if err := os.MkdirAll(dir, 0755); err != nil {
				t.Fatal(err)
			}
			if err := os.WriteFile(filepath.Join(dir, "shared.md"), []byte(tc.include), 0644); err != nil {
				t.Fatal(err)
			}
			got := stepRefWarnings(diagnoseOK(t, path))
			if len(got) != tc.want {
				t.Fatalf("got %d warnings %q, want %d", len(got), got, tc.want)
			}
			if tc.want == 1 && !strings.Contains(got[0], `step "s": prompt`) {
				t.Errorf("warning %q does not name the including field", got[0])
			}
		})
	}
}

func TestDiagnoseFileOnly_UnknownStepRef(t *testing.T) {
	isolateHome(t)
	diags, err := DiagnoseFileOnly(writeTempConfig(t, `
workflows:
  - name: w
    steps:
      - name: s
        prompt: "{{steps.ghost.context}}"
`))
	if err != nil {
		t.Fatalf("DiagnoseFileOnly: %v", err)
	}
	if got := stepRefWarnings(diags); len(got) != 1 {
		t.Fatalf("got %d warnings %q, want 1", len(got), got)
	}
}

const globalGhostRefYAML = `workflows:
  - name: globalwf
    steps:
      - name: s
        prompt: "{{steps.ghost.context}}"
`

func TestDiagnose_UnknownStepRefNotBlamedOnAdoptingProject(t *testing.T) {
	home := isolateHome(t)
	writeGlobalConfig(t, home, globalGhostRefYAML)
	if got := stepRefWarnings(diagnoseOK(t, writeTempConfig(t, "workflows:\n  - globalwf\n"))); len(got) != 0 {
		t.Fatalf("project blamed for a global workflow's ref: %q", got)
	}
}

func TestDiagnose_UnknownStepRefOnGlobalFileItself(t *testing.T) {
	home := isolateHome(t)
	path := writeGlobalConfig(t, home, globalGhostRefYAML)
	if got := stepRefWarnings(diagnoseOK(t, path)); len(got) != 1 {
		t.Fatalf("got %d warnings %q, want 1", len(got), got)
	}
}

const globalTheWorkYAML = `workflows:
  - name: the-work
    steps:
      - name: planning
        prompt: "plan"
      - name: implementing
        prompt: "implement"
      - name: reviewing
        prompt: "review"
`

func TestDiagnose_OverlayDropsGlobalSteps(t *testing.T) {
	for _, tc := range []struct {
		name, project string
		want          []string
	}{
		{
			name: "ref plus inline drops one",
			project: `workflows:
  - name: the-work
    steps:
      - planning
      - name: implementing
        prompt: "local"
`,
			want: []string{`workflow "the-work": overlay drops global steps: reviewing`},
		},
		{
			name: "several dropped in base order",
			project: `workflows:
  - name: the-work
    steps:
      - implementing
`,
			want: []string{`workflow "the-work": overlay drops global steps: planning, reviewing`},
		},
		{
			name: "every step kept",
			project: `workflows:
  - name: the-work
    steps:
      - planning
      - name: implementing
        prompt: "local"
      - reviewing
`,
		},
		{
			name: "branch name redefines a global step",
			project: `workflows:
  - name: the-work
    steps:
      - planning
      - implementing
      - name: checks
        parallel:
          branches:
            - name: reviewing
              prompt: "local"
`,
		},
		{
			name: "fanout node name redefines a global step",
			project: `workflows:
  - name: child
    steps:
      - name: c
        prompt: "child"
  - name: the-work
    steps:
      - planning
      - implementing
      - name: units
        fanout:
          workflow: child
          nodes:
            - name: reviewing
              input: "r"
`,
		},
		{
			name: "inline-only shadow",
			project: `workflows:
  - name: the-work
    steps:
      - name: planning
        prompt: "local"
`,
		},
		{
			name: "no same-name global workflow",
			project: `workflows:
  - name: other
    steps:
      - name: a
        prompt: "x"
`,
		},
	} {
		t.Run(tc.name, func(t *testing.T) {
			dir := setupGlobalAndProject(t, globalTheWorkYAML, nil, tc.project, nil)
			got := dropWarnings(diagnoseOK(t, filepath.Join(dir, ".sakusen.yml")))
			if len(got) != len(tc.want) {
				t.Fatalf("got %q, want %q", got, tc.want)
			}
			for i := range tc.want {
				if !strings.Contains(got[i], tc.want[i]) {
					t.Errorf("warning %q missing %q", got[i], tc.want[i])
				}
			}
		})
	}
}

func TestDiagnose_FileOverlayDropsGlobalSteps(t *testing.T) {
	dir := setupGlobalAndProject(t, globalTheWorkYAML, nil,
		"workflows:\n  - the-work\n",
		map[string]string{
			".sakusen/workflows/the-work.yml": "steps:\n  - planning\n  - implementing\n",
		})
	got := dropWarnings(diagnoseOK(t, filepath.Join(dir, ".sakusen.yml")))
	if len(got) != 1 || !strings.Contains(got[0], "overlay drops global steps: reviewing") {
		t.Fatalf("got %q, want one warning naming reviewing", got)
	}
}

// An overlay that keeps a step by bare ref but drops the group its prompt
// reads triggers both warnings.
func TestDiagnose_OverlayDropsReferencedGroup(t *testing.T) {
	dir := setupGlobalAndProject(t, `workflows:
  - name: gated
    steps:
      - name: review-dimensions
        parallel:
          branches:
            - name: correctness
              prompt: "c"
            - name: style
              prompt: "s"
      - name: reviewing
        prompt: "Reviewers said: {{steps.review-dimensions.context}}"
`, nil, `workflows:
  - name: gated
    steps:
      - reviewing
`, nil)
	diags := diagnoseOK(t, filepath.Join(dir, ".sakusen.yml"))
	if got := dropWarnings(diags); len(got) != 1 || !strings.Contains(got[0], `workflow "gated": overlay drops global steps: review-dimensions`) {
		t.Errorf("drop warnings = %q", got)
	}
	got := stepRefWarnings(diags)
	if len(got) != 1 || !strings.Contains(got[0], `step "reviewing"`) || !strings.Contains(got[0], "{{steps.review-dimensions.context}}") {
		t.Errorf("step-ref warnings = %q", got)
	}
	dropIdx, refIdx := -1, -1
	for i, d := range diags {
		switch {
		case strings.Contains(d.Message, "overlay drops global steps"):
			dropIdx = i
		case strings.Contains(d.Message, "names no step or branch"):
			refIdx = i
		}
	}
	if dropIdx < 0 || refIdx < 0 || dropIdx > refIdx {
		t.Errorf("drop warning at %d must precede step-ref warning at %d", dropIdx, refIdx)
	}
}
