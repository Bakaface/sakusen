package config

import (
	"path/filepath"
	"strings"
	"testing"
	"time"
)

const idleWorkflowYml = `
workflows:
  - name: wf
    %s
    steps:
      - name: plain
        prompt: p
      - name: step
        prompt: p
        %s
      - name: group
        %s
        parallel:
          branches:
            - name: inherits
              prompt: p
            - name: own
              prompt: p
              %s
`

func idleProject(t *testing.T, top, wf, step, group, branch string) string {
	t.Helper()
	yml := idleWorkflowYml
	for _, v := range []string{wf, step, group, branch} {
		yml = strings.Replace(yml, "%s", v, 1)
	}
	return writeProject(t, top+"\n"+yml)
}

func TestStepIdleTimeoutTiers(t *testing.T) {
	tests := []struct {
		name                     string
		globalYaml, globalSakYml string
		top, wf, step            string
		group, branch            string
		stepName                 string
		want                     time.Duration
	}{
		{name: "default", stepName: "step", want: DefaultIdleTimeout},
		{name: "global config.yaml", globalYaml: "idle_timeout: 20m\n", stepName: "step", want: 20 * time.Minute},
		{name: "global sakusen.yml", globalSakYml: "idle_timeout: 25m\n", stepName: "step", want: 25 * time.Minute},
		{name: "project overrides global", globalYaml: "idle_timeout: 20m\n", top: "idle_timeout: 10m\n", stepName: "step", want: 10 * time.Minute},
		{name: "unset project keeps global", globalYaml: "idle_timeout: 20m\n", top: "max_workers: 2\n", stepName: "step", want: 20 * time.Minute},
		{name: "workflow overrides project", top: "idle_timeout: 10m\n", wf: "idle_timeout: 5m", stepName: "plain", want: 5 * time.Minute},
		{name: "step overrides workflow", wf: "idle_timeout: 5m", step: "idle_timeout: 2m", stepName: "step", want: 2 * time.Minute},
		{name: "explicit zero at step disables", wf: "idle_timeout: 5m", step: `idle_timeout: "0"`, stepName: "step", want: 0},
		{name: "explicit 0s at project disables", globalYaml: "idle_timeout: 20m\n", top: "idle_timeout: 0s\n", stepName: "step", want: 0},
		{name: "branch inherits group", wf: "idle_timeout: 5m", group: "idle_timeout: 3m", stepName: "inherits", want: 3 * time.Minute},
		{name: "branch overrides group", group: "idle_timeout: 3m", branch: "idle_timeout: 1m", stepName: "own", want: time.Minute},
		{name: "branch falls back to workflow", wf: "idle_timeout: 5m", stepName: "inherits", want: 5 * time.Minute},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			_, homeDir, _ := writeGlobalConfigYaml(t, tt.globalYaml)
			if tt.globalSakYml != "" {
				writeGlobalSakusenYml(t, homeDir, tt.globalSakYml)
			}
			dir := idleProject(t, tt.top, tt.wf, tt.step, tt.group, tt.branch)
			cfg, err := LoadForProject(dir)
			if err != nil {
				t.Fatalf("LoadForProject: %v", err)
			}
			wf := cfg.GetTaskWorkflow("wf")
			if wf == nil {
				t.Fatal("workflow wf not found")
			}
			step := findRetryTestStep(t, wf, tt.stepName)
			if got := cfg.StepIdleTimeout(wf, &step); got != tt.want {
				t.Errorf("StepIdleTimeout = %s, want %s", got, tt.want)
			}
			if err := ValidateFile(filepath.Join(dir, ".sakusen.yml")); err != nil {
				t.Errorf("ValidateFile: %v", err)
			}
		})
	}
}

func TestStepIdleTimeoutNilSafe(t *testing.T) {
	if got := (&Config{}).StepIdleTimeout(nil, nil); got != DefaultIdleTimeout {
		t.Errorf("zero Config StepIdleTimeout = %s, want %s", got, DefaultIdleTimeout)
	}
	d := 7 * time.Minute
	if got := (&Config{IdleTimeout: &d}).StepIdleTimeout(nil, nil); got != 7*time.Minute {
		t.Errorf("StepIdleTimeout(nil, nil) = %s, want 7m", got)
	}
}

func TestIdleTimeoutValidationErrors(t *testing.T) {
	type tc struct {
		name, val                    string
		top, wf, step, group, branch string
		wantTier                     string
	}
	var tests []tc
	for _, val := range []string{"abc", "-1m"} {
		q := `idle_timeout: "` + val + `"`
		tests = append(tests,
			tc{name: "project " + val, val: val, top: q + "\n", wantTier: "project"},
			tc{name: "workflow " + val, val: val, wf: q, wantTier: `workflow "wf"`},
			tc{name: "step " + val, val: val, step: q, wantTier: `workflow "wf": step "step"`},
			tc{name: "group " + val, val: val, group: q, wantTier: `workflow "wf": step "group"`},
			tc{name: "branch " + val, val: val, branch: q, wantTier: `workflow "wf": step "group" branch "own"`},
		)
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			writeGlobalConfigYaml(t, "")
			dir := idleProject(t, tt.top, tt.wf, tt.step, tt.group, tt.branch)
			val := tt.val
			check := func(what string, err error) {
				t.Helper()
				if err == nil {
					t.Errorf("%s: want error", what)
					return
				}
				msg := err.Error()
				if !strings.Contains(msg, tt.wantTier) || !strings.Contains(msg, `idle_timeout "`+val+`"`) {
					t.Errorf("%s err = %q, want tier %q and value %q", what, msg, tt.wantTier, val)
				}
			}
			_, err := LoadForProject(dir)
			check("LoadForProject", err)
			t.Chdir(dir)
			_, err = Load()
			check("Load", err)
			_, err = Diagnose(filepath.Join(dir, ".sakusen.yml"))
			check("Diagnose", err)
			_, err = DiagnoseFileOnly(filepath.Join(dir, ".sakusen.yml"))
			check("DiagnoseFileOnly", err)
		})
	}
}

func TestIdleTimeoutGlobalInvalidFailsLoad(t *testing.T) {
	for _, tt := range []struct{ name, globalYaml, globalSakYml string }{
		{name: "config.yaml", globalYaml: "idle_timeout: abc\n"},
		{name: "sakusen.yml", globalSakYml: "idle_timeout: -1m\n"},
	} {
		t.Run(tt.name, func(t *testing.T) {
			_, homeDir, _ := writeGlobalConfigYaml(t, tt.globalYaml)
			if tt.globalSakYml != "" {
				writeGlobalSakusenYml(t, homeDir, tt.globalSakYml)
			}
			dir := writeProject(t, "max_workers: 2\n")
			if _, err := LoadForProject(dir); err == nil || !strings.HasPrefix(err.Error(), "global: invalid idle_timeout") {
				t.Errorf("LoadForProject err = %v, want global idle_timeout error", err)
			}
			t.Chdir(dir)
			if _, err := Load(); err == nil || !strings.HasPrefix(err.Error(), "global: invalid idle_timeout") {
				t.Errorf("Load err = %v, want global idle_timeout error", err)
			}
		})
	}
}
