package config

import (
	"fmt"
	"strings"
	"testing"
)

func parseEdit(t *testing.T, cfg *Config, yml string) *WorkflowConfig {
	t.Helper()
	res := ParseDynamicWorkflow([]byte(yml), cfg)
	if len(res.Errors) > 0 {
		t.Fatalf("parse: %v", res.Errors)
	}
	return res.Workflow
}

const editBaseYAML = `steps:
  - name: plan
    prompt: p
  - name: build
    prompt: b
  - name: ship
    prompt: s
`

func editViolations(t *testing.T, oldYAML, newYAML string, frozenEnd int, used ...string) []WorkflowError {
	t.Helper()
	cfg := dynamicBase(t)
	usedNames := make(map[string]bool, len(used))
	for _, n := range used {
		usedNames[n] = true
	}
	return FrozenEditViolations(parseEdit(t, cfg, oldYAML), parseEdit(t, cfg, newYAML), []byte(newYAML), frozenEnd, usedNames)
}

func TestFrozenEdit_FormattingOnlyPasses(t *testing.T) {
	reformatted := "# a comment\nsteps:\n  - {name: plan, prompt: \"p\"}\n  - prompt: b\n    name: build\n  - name: ship\n    prompt: s\n"
	if errs := editViolations(t, editBaseYAML, reformatted, 2); len(errs) != 0 {
		t.Errorf("violations = %v", errs)
	}
}

func TestFrozenEdit_FrozenStepRules(t *testing.T) {
	cases := []struct {
		name, updated string
		want          []string
	}{
		{"changed", "steps:\n  - name: plan\n    prompt: edited\n  - name: build\n    prompt: b\n", []string{`step "plan" at position 1`, "must stay identical", "it was changed"}},
		{"moved", "steps:\n  - name: build\n    prompt: b\n  - name: plan\n    prompt: p\n", []string{`step "plan" at position 1`, `found step "build" here`}},
		{"removed", "steps:\n  - name: plan\n    prompt: p\n", []string{`step "build" at position 2`, "it was removed"}},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			errs := editViolations(t, editBaseYAML, tc.updated, 1)
			if len(errs) == 0 {
				t.Fatal("no violations")
			}
			for _, want := range tc.want {
				if !strings.Contains(errs[0].Error(), want) {
					t.Errorf("error %q lacks %q", errs[0].Error(), want)
				}
			}
			if errs[0].Kind != issueFrozenStep || !strings.HasPrefix(errs[0].Path, "steps[") {
				t.Errorf("kind/path = %s %s", errs[0].Kind, errs[0].Path)
			}
		})
	}
}

func TestFrozenEdit_LaterStepsMayChange(t *testing.T) {
	cases := map[string]string{
		"added":     editBaseYAML + "  - name: extra\n    prompt: e\n",
		"removed":   "steps:\n  - name: plan\n    prompt: p\n",
		"reordered": "steps:\n  - name: plan\n    prompt: p\n  - name: ship\n    prompt: s\n  - name: build\n    prompt: b\n",
	}
	for name, updated := range cases {
		t.Run(name, func(t *testing.T) {
			if errs := editViolations(t, editBaseYAML, updated, 0); len(errs) != 0 {
				t.Errorf("violations = %v", errs)
			}
		})
	}
}

func TestFrozenThrough(t *testing.T) {
	cfg := dynamicBase(t)
	wf := parseEdit(t, cfg, `steps:
  - name: a
    prompt: x
  - name: b
    prompt: x
  - name: c
    prompt: x
    loop: {goto: b, max_iterations: 2}
  - name: d
    prompt: x
    loop: {goto: d, max_iterations: 2}
  - name: e
    prompt: x
`)
	cases := []struct{ current, want int }{
		{0, 0},                 // before the loop
		{1, 2},                 // loop start reaches its end
		{2, 2},                 // the loop step itself
		{3, 3},                 // self-loop
		{4, 4},                 // after every loop
		{7, len(wf.Steps) - 1}, // past the end
	}
	for _, tc := range cases {
		if got := wf.FrozenThrough(tc.current); got != tc.want {
			t.Errorf("FrozenThrough(%d) = %d, want %d", tc.current, got, tc.want)
		}
	}
}

func TestFrozenThrough_LoopsSharingAStep(t *testing.T) {
	cfg := dynamicBase(t)
	const steps = `steps:
  - name: a
    prompt: x
  - name: b
    prompt: x
  - name: c
    prompt: x
    loop: {goto: %s, max_iterations: 2}
  - name: d
    prompt: x
    loop: {goto: %s, max_iterations: 2}
`
	cases := []struct {
		name          string
		gotoC, gotoD  string
		current, want int
	}{
		{"shared start reaches the later end", "b", "b", 1, 3},
		{"shared start, inside the shorter loop", "b", "b", 2, 3},
		{"shared boundary, first loop only", "b", "c", 1, 2},
		{"shared boundary, in both loops", "b", "c", 2, 3},
		{"strictly inside a loop", "a", "d", 1, 2},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			wf := parseEdit(t, cfg, fmt.Sprintf(steps, tc.gotoC, tc.gotoD))
			if got := wf.FrozenThrough(tc.current); got != tc.want {
				t.Errorf("FrozenThrough(%d) = %d, want %d", tc.current, got, tc.want)
			}
		})
	}
}

func TestFrozenEdit_GroupAndFanoutFrozenWhole(t *testing.T) {
	const parallelYAML = `steps:
  - name: group
    parallel:
      branches:
        - {name: a, prompt: x}
        - {name: b, prompt: x}
  - name: after
    prompt: y
`
	changedBranch := strings.Replace(parallelYAML, "{name: b, prompt: x}", "{name: b, prompt: z}", 1)
	if errs := editViolations(t, parallelYAML, changedBranch, 0); len(errs) != 1 || errs[0].Kind != issueFrozenStep {
		t.Errorf("parallel violations = %v", errs)
	}

	const fanoutYAML = `steps:
  - name: src
    prompt: x
  - name: spread
    fanout: {from: src, workflow: child}
`
	changedFanout := strings.Replace(fanoutYAML, "workflow: child", "workflow: merging-child", 1)
	if errs := editViolations(t, fanoutYAML, changedFanout, 1); len(errs) != 1 || errs[0].Value != "spread" {
		t.Errorf("fanout violations = %v", errs)
	}
}

func TestFrozenEdit_WorkflowFields(t *testing.T) {
	cases := []struct{ name, oldLine, newLine, path string }{
		{"on_complete", "on_complete: merge\n", "on_complete: commit\n", "on_complete"},
		{"agent", "agent: claude\n", "agent: codex\n", "agent"},
		{"pin target", "target: main\n", "target: dev\n", "target"},
		{"pin added", "", "branch: x\n", "branch"},
		{"retry", "retry: {max_attempts: 2}\n", "retry: {max_attempts: 3}\n", "retry"},
		{"idle_timeout", "idle_timeout: 1m\n", "idle_timeout: 2m\n", "idle_timeout"},
	}
	const steps = "steps:\n  - name: one\n    prompt: x\n"
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			errs := editViolations(t, tc.oldLine+steps, tc.newLine+steps, 0)
			if len(errs) != 1 || errs[0].Kind != issueFrozenWorkflowField || errs[0].Path != tc.path {
				t.Errorf("violations = %v", errs)
			}
		})
	}
}

func TestFrozenEdit_NormalizedFieldsPass(t *testing.T) {
	const steps = "steps:\n  - name: one\n    prompt: x\n"
	if errs := editViolations(t, "input: a\nworkdir: d/\n"+steps, "input: \" a \"\nworkdir: ./d\n"+steps, 0); len(errs) != 0 {
		t.Errorf("violations = %v", errs)
	}
}

func TestFrozenEdit_NameReuse(t *testing.T) {
	cases := []struct{ name, tail, used, want string }{
		{"step", "  - name: x\n    prompt: y\n", "x", `step "x" at position 2`},
		{"branch", "  - name: g\n    parallel:\n      branches:\n        - {name: b1, prompt: x}\n", "b1", `"b1" in step "g" at position 2`},
		{"node", "  - name: f\n    fanout:\n      workflow: child\n      nodes:\n        - {name: n1, input: x}\n", "n1", `"n1" in step "f" at position 2`},
	}
	const head = "steps:\n  - name: plan\n    prompt: p\n"
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			errs := editViolations(t, head, head+tc.tail, 0, tc.used)
			if len(errs) != 1 || errs[0].Kind != issueStepNameReused || !strings.Contains(errs[0].Message, tc.want) {
				t.Errorf("violations = %v", errs)
			}
		})
	}
}

func TestFrozenEdit_AllViolationsReportedWithLines(t *testing.T) {
	updated := "on_complete: none\nsteps:\n  - name: moved\n    prompt: z\n  - name: gone-from-here\n    prompt: z\n  - name: reused\n    prompt: y\n"
	errs := editViolations(t, "on_complete: merge\n"+editBaseYAML, updated, 1, "reused")
	if len(errs) != 4 {
		t.Fatalf("violations = %v", errs)
	}
	for _, e := range errs {
		if e.Line == 0 {
			t.Errorf("no line: %v", e)
		}
	}
}
