package main

import (
	"bytes"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// isolateGlobalConfig redirects HOME and XDG_CONFIG_HOME to empty temp dirs so
// that the real ~/.sakusen.yml is not loaded during validation. This prevents
// the user's global config (which may use an old format) from interfering with
// tests that exercise config.Diagnose.
func isolateGlobalConfig(t *testing.T) {
	t.Helper()
	t.Setenv("HOME", t.TempDir())
	t.Setenv("XDG_CONFIG_HOME", t.TempDir())
}

func writeValidateFixture(t *testing.T, contents string) string {
	t.Helper()
	dir := t.TempDir()
	path := filepath.Join(dir, ".sakusen.yml")
	if err := os.WriteFile(path, []byte(contents), 0644); err != nil {
		t.Fatalf("write fixture: %v", err)
	}
	return path
}

func TestValidateCmd_ExplicitPath_Valid(t *testing.T) {
	isolateGlobalConfig(t)
	path := writeValidateFixture(t, `
workflows:
  - name: default
    steps:
      - name: implementing
        prompt: "x"
`)
	err := validateCmd.RunE(validateCmd, []string{path})
	if err != nil {
		t.Fatalf("expected valid config, got: %v", err)
	}
}

func TestValidateCmd_ExplicitPath_Invalid(t *testing.T) {
	isolateGlobalConfig(t)
	path := writeValidateFixture(t, "on_complete: boom\n")
	err := validateCmd.RunE(validateCmd, []string{path})
	if err == nil {
		t.Fatal("expected validation error")
	}
	if !strings.Contains(err.Error(), "on_complete") {
		t.Errorf("expected on_complete error, got: %v", err)
	}
}

func TestValidateCmd_MissingFile(t *testing.T) {
	isolateGlobalConfig(t)
	missing := filepath.Join(t.TempDir(), "nope.yml")
	err := validateCmd.RunE(validateCmd, []string{missing})
	if err == nil {
		t.Fatal("expected error for missing file")
	}
	if !strings.Contains(err.Error(), "not found") {
		t.Errorf("expected not found error, got: %v", err)
	}
}

func TestValidateCmd_DefaultPath_UsesCwd(t *testing.T) {
	isolateGlobalConfig(t)
	dir := t.TempDir()
	if err := os.WriteFile(filepath.Join(dir, ".sakusen.yml"), []byte(`
workflows:
  - name: default
    steps:
      - name: a
        prompt: "x"
`), 0644); err != nil {
		t.Fatal(err)
	}

	orig, _ := os.Getwd()
	defer os.Chdir(orig)
	if err := os.Chdir(dir); err != nil {
		t.Fatal(err)
	}

	if err := validateCmd.RunE(validateCmd, nil); err != nil {
		t.Fatalf("expected default-path validation to pass, got: %v", err)
	}
}

func TestValidateCmd_DefaultPath_NoConfig(t *testing.T) {
	isolateGlobalConfig(t)
	dir := t.TempDir()
	orig, _ := os.Getwd()
	defer os.Chdir(orig)
	if err := os.Chdir(dir); err != nil {
		t.Fatal(err)
	}

	err := validateCmd.RunE(validateCmd, nil)
	if err == nil {
		t.Fatal("expected error when no .sakusen.yml in cwd")
	}
	if !strings.Contains(err.Error(), "no .sakusen.yml") {
		t.Errorf("expected 'no .sakusen.yml' error, got: %v", err)
	}
}

func TestValidateCmd_FileOnlySkipsAgentRefResolution(t *testing.T) {
	isolateGlobalConfig(t)
	path := writeValidateFixture(t, `
workflows:
  - name: default
    steps:
      - name: implementing
        prompt: "x"
        agent: claude:fable
`)
	err := validateCmd.RunE(validateCmd, []string{path})
	if err == nil || !strings.Contains(err.Error(), `unknown agent "claude:fable"`) {
		t.Fatalf("expected unknown agent error, got: %v", err)
	}

	if err := validateCmd.Flags().Set("file-only", "true"); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = validateCmd.Flags().Set("file-only", "false") })
	if err := validateCmd.RunE(validateCmd, []string{path}); err != nil {
		t.Fatalf("expected --file-only to pass, got: %v", err)
	}
}

const fanoutValidateFixture = `
agents:
  claude:
    command: "claude -p"
workflows:
  - name: unit
    steps:
      - name: build
        prompt: "build"
  - name: unit-human
    steps:
      - name: approve
        prompt: "approve"
        human: true
  - name: planner
    steps:
      - name: plan
        prompt: "plan"
      - name: units
        fanout:
          from: %FROM%
          workflow: %CHILD%
%EXTRA%`

func fanoutFixture(from, child, extra string) string {
	return strings.NewReplacer("%FROM%", from, "%CHILD%", child, "%EXTRA%", extra).Replace(fanoutValidateFixture)
}

func TestValidate_FanoutValid(t *testing.T) {
	isolateGlobalConfig(t)
	path := writeValidateFixture(t, fanoutFixture("plan", "unit", ""))
	if err := validateCmd.RunE(validateCmd, []string{path}); err != nil {
		t.Fatalf("expected valid fanout config, got: %v", err)
	}
}

func TestValidate_FanoutRejects(t *testing.T) {
	cases := []struct {
		name, from, child, extra, wantErr string
	}{
		{"from not earlier", "units", "unit", "", "must name an earlier step"},
		{"human child", "plan", "unit-human", "", "has human: true"},
		{"loop over fanout", "plan", "unit", `      - name: check
        prompt: "check"
        loop:
          goto: plan
          max_iterations: 2
`, "loop range contains fanout step"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			isolateGlobalConfig(t)
			path := writeValidateFixture(t, fanoutFixture(tc.from, tc.child, tc.extra))
			err := validateCmd.RunE(validateCmd, []string{path})
			if err == nil || !strings.Contains(err.Error(), tc.wantErr) {
				t.Fatalf("validate err = %v, want it to contain %q", err, tc.wantErr)
			}
		})
	}
}

const fanoutNodesValidateFixture = `
agents:
  claude:
    command: "claude -p"
workflows:
  - name: unit
    on_complete: merge
    steps:
      - name: build
        prompt: "build"
  - name: planner
    steps:
      - name: plan
        prompt: "plan"
      - name: units
        fanout:
          workflow: unit
          nodes:
            - name: api
              input: "api"
%NODES%`

func TestValidate_FanoutNodes(t *testing.T) {
	cases := []struct {
		name, nodes, wantErr string
	}{
		{"valid", `            - name: ui
              input: "{{steps.api.context}} {{steps.plan.context}}"
              needs: [api]
`, ""},
		{"cycle", `            - name: a
              input: "a"
              needs: [b]
            - name: b
              input: "b"
              needs: [a]
`, "a -> b -> a"},
		{"non-need reference", `            - name: ui
              input: "{{steps.api.context}}"
`, `fanout node "ui" input references {{steps.api.context}}`},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			isolateGlobalConfig(t)
			path := writeValidateFixture(t, strings.Replace(fanoutNodesValidateFixture, "%NODES%", tc.nodes, 1))
			err := validateCmd.RunE(validateCmd, []string{path})
			if tc.wantErr == "" {
				if err != nil {
					t.Fatalf("expected valid nodes config, got: %v", err)
				}
				return
			}
			if err == nil || !strings.Contains(err.Error(), tc.wantErr) {
				t.Fatalf("validate err = %v, want it to contain %q", err, tc.wantErr)
			}
		})
	}
}

// A needed node's workflow may inherit on_complete: merge from the project's
// top level; validate must apply that cascade, not the built-in default.
func TestValidate_FanoutNodesTopLevelOnComplete(t *testing.T) {
	nodes := `            - name: ui
              input: "{{steps.api.context}}"
              needs: [api]
`
	fixture := strings.Replace(strings.Replace(fanoutNodesValidateFixture, "%NODES%", nodes, 1), "    on_complete: merge\n", "", 1)
	for _, tc := range []struct{ name, top, wantErr string }{
		{"inherits merge", "on_complete: merge\n", ""},
		{"inherits commit", "on_complete: commit\n", `must have on_complete: merge (got "commit")`},
	} {
		t.Run(tc.name, func(t *testing.T) {
			isolateGlobalConfig(t)
			path := writeValidateFixture(t, tc.top+fixture)
			err := validateCmd.RunE(validateCmd, []string{path})
			if tc.wantErr == "" {
				if err != nil {
					t.Fatalf("expected valid nodes config, got: %v", err)
				}
				return
			}
			if err == nil || !strings.Contains(err.Error(), tc.wantErr) {
				t.Fatalf("validate err = %v, want it to contain %q", err, tc.wantErr)
			}
		})
	}
}

// TestValidateCmd_OverlayDropWarnings verifies an overlay that keeps a step by
// bare ref but drops the global group its prompt reads validates with both
// warnings printed.
func TestValidateCmd_OverlayDropWarnings(t *testing.T) {
	isolateGlobalConfig(t)
	if err := os.WriteFile(filepath.Join(os.Getenv("HOME"), ".sakusen.yml"), []byte(`
workflows:
  - name: gated
    steps:
      - name: review-dimensions
        parallel:
          branches:
            - name: correctness
              prompt: "c"
      - name: reviewing
        prompt: "Reviewers said: {{steps.review-dimensions.context}}"
`), 0644); err != nil {
		t.Fatal(err)
	}
	path := writeValidateFixture(t, `
workflows:
  - name: gated
    steps:
      - reviewing
`)
	var out bytes.Buffer
	validateCmd.SetOut(&out)
	t.Cleanup(func() { validateCmd.SetOut(nil) })

	if err := validateCmd.RunE(validateCmd, []string{path}); err != nil {
		t.Fatalf("expected valid config, got: %v", err)
	}
	got := out.String()
	for _, want := range []string{
		`warning: workflow "gated": overlay drops global steps: review-dimensions`,
		`warning: workflow "gated": step "reviewing": prompt references {{steps.review-dimensions.context}}`,
		"is valid",
	} {
		if !strings.Contains(got, want) {
			t.Errorf("output missing %q:\n%s", want, got)
		}
	}
}

func writeDynamicWorkflow(t *testing.T, contents string) string {
	t.Helper()
	isolateGlobalConfig(t)
	dir := t.TempDir()
	if err := os.WriteFile(filepath.Join(dir, ".sakusen.yml"), []byte("agents:\n  claude:\n    command: claude\n"), 0644); err != nil {
		t.Fatalf("write config: %v", err)
	}
	t.Chdir(dir)
	path := filepath.Join(dir, "dyn.yml")
	if err := os.WriteFile(path, []byte(contents), 0644); err != nil {
		t.Fatalf("write workflow: %v", err)
	}
	if err := validateCmd.Flags().Set("workflow", path); err != nil {
		t.Fatalf("set flag: %v", err)
	}
	t.Cleanup(func() { _ = validateCmd.Flags().Set("workflow", "") })
	return path
}

func runValidateCapture(t *testing.T, args []string) (string, error) {
	t.Helper()
	var out bytes.Buffer
	validateCmd.SetOut(&out)
	t.Cleanup(func() { validateCmd.SetOut(nil) })
	err := validateCmd.RunE(validateCmd, args)
	return out.String(), err
}

func TestValidateCmd_Workflow_Valid(t *testing.T) {
	path := writeDynamicWorkflow(t, "steps:\n  - {name: a, prompt: b}\n")
	out, err := runValidateCapture(t, nil)
	if err != nil {
		t.Fatalf("expected valid: %v", err)
	}
	if !strings.Contains(out, path+" is valid") {
		t.Errorf("output = %q", out)
	}
}

func TestValidateCmd_Workflow_ReportsAllErrors(t *testing.T) {
	path := writeDynamicWorkflow(t, "bogus: 1\nsteps:\n  - name: a\n    agent: claud\n")
	_, err := runValidateCapture(t, nil)
	if err == nil {
		t.Fatal("expected an error")
	}
	for _, want := range []string{
		path + `: error: bogus (line 1): unknown field "bogus"`,
		path + `: error: steps[0].agent (line 4): unknown agent "claud"; known: claude`,
		path + ": 2 error(s)",
	} {
		if !strings.Contains(err.Error(), want) {
			t.Errorf("missing %q in:\n%v", want, err)
		}
	}
}

func TestValidateCmd_Workflow_ShowsWarnings(t *testing.T) {
	path := writeDynamicWorkflow(t, "steps:\n  - {name: a, prompt: '{{steps.b}}'}\n")
	out, err := runValidateCapture(t, nil)
	if err != nil {
		t.Fatalf("warnings must not fail: %v", err)
	}
	if !strings.Contains(out, path+": warning: steps[0].prompt (line 2):") {
		t.Errorf("output = %q", out)
	}
}

func TestValidateCmd_Workflow_Conflicts(t *testing.T) {
	path := writeDynamicWorkflow(t, "steps:\n  - {name: a, prompt: b}\n")
	if err := validateCmd.RunE(validateCmd, []string{path}); err == nil || !strings.Contains(err.Error(), "--workflow cannot be combined") {
		t.Errorf("path conflict: %v", err)
	}
	if err := validateCmd.Flags().Set("file-only", "true"); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = validateCmd.Flags().Set("file-only", "false") })
	if err := validateCmd.RunE(validateCmd, nil); err == nil || !strings.Contains(err.Error(), "--workflow cannot be combined") {
		t.Errorf("file-only conflict: %v", err)
	}
}

func TestValidateCmd_Workflow_MissingFile(t *testing.T) {
	path := writeDynamicWorkflow(t, "steps: []\n")
	if err := validateCmd.Flags().Set("workflow", path+".nope"); err != nil {
		t.Fatal(err)
	}
	if err := validateCmd.RunE(validateCmd, nil); err == nil || !strings.Contains(err.Error(), "read workflow file") {
		t.Errorf("got %v", err)
	}
}

func TestValidateCmd_Workflow_WarningsAlongsideErrors(t *testing.T) {
	path := writeDynamicWorkflow(t, "bogus: 1\nsteps:\n  - {name: a, prompt: '{{steps.b}}'}\n")
	_, err := runValidateCapture(t, nil)
	if err == nil {
		t.Fatal("expected an error")
	}
	for _, want := range []string{path + ": warning: steps[0].prompt (line 3):", path + ": error: bogus (line 1):"} {
		if !strings.Contains(err.Error(), want) {
			t.Errorf("missing %q in:\n%v", want, err)
		}
	}
}

func TestValidateCmd_Workflow_ConfigLoadFailure(t *testing.T) {
	path := writeDynamicWorkflow(t, "steps:\n  - {name: a, prompt: b}\n")
	if err := os.WriteFile(filepath.Join(filepath.Dir(path), ".sakusen.yml"), []byte("on_complete: [\n"), 0644); err != nil {
		t.Fatal(err)
	}
	prev := cfg
	cfg = nil
	t.Cleanup(func() { cfg = prev })
	if _, err := runValidateCapture(t, nil); err == nil || !strings.Contains(err.Error(), "load config") {
		t.Errorf("got %v", err)
	}
}
