package config

import (
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestRetryConfigDefaults(t *testing.T) {
	writeGlobalConfigYaml(t, "")

	cfg, err := LoadForProject(writeProject(t, "max_workers: 2\n"))
	if err != nil {
		t.Fatalf("LoadForProject: %v", err)
	}
	if got, want := cfg.StepRetry(nil, nil), DefaultRetryPolicy(); got != want {
		t.Errorf("StepRetry(nil, nil) = %+v, want %+v", got, want)
	}
	want := RetryPolicy{MaxAttempts: 5, BackoffMin: 30 * time.Second, BackoffMax: 15 * time.Minute, QuotaWait: 30 * time.Minute, MaxResumes: 3, MaxTimeouts: 1}
	if cfg.RetryPolicy != want {
		t.Errorf("RetryPolicy = %+v, want %+v", cfg.RetryPolicy, want)
	}
}

const retryWorkflowYml = `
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
              retry: {max_attempts: 9}
`

func retryProject(t *testing.T, top, wf, step, group string) string {
	t.Helper()
	yml := top + "\n" + strings.Replace(strings.Replace(strings.Replace(retryWorkflowYml, "%s", wf, 1), "%s", step, 1), "%s", group, 1)
	return writeProject(t, yml)
}

func TestRetryConfigTiers(t *testing.T) {
	tests := []struct {
		name                     string
		globalYaml, globalSakYml string
		top, wf, step, group     string
		stepName                 string
		want                     RetryPolicy
	}{
		{
			name:       "global config.yaml overrides",
			globalYaml: "retry:\n  max_attempts: 2\n",
			stepName:   "step",
			want:       RetryPolicy{2, DefaultRetryBackoffMin, DefaultRetryBackoffMax, DefaultRetryQuotaWait, DefaultRetryMaxResumes, DefaultRetryMaxTimeouts},
		},
		{
			name:         "global .sakusen.yml overrides config.yaml",
			globalYaml:   "retry:\n  max_attempts: 2\n  backoff_min: 1s\n",
			globalSakYml: "retry:\n  max_attempts: 3\n",
			stepName:     "step",
			want:         RetryPolicy{3, time.Second, DefaultRetryBackoffMax, DefaultRetryQuotaWait, DefaultRetryMaxResumes, DefaultRetryMaxTimeouts},
		},
		{
			name:         "project overrides global",
			globalSakYml: "retry:\n  max_attempts: 3\n  quota_wait: 1h\n",
			top:          "retry:\n  max_attempts: 4\n",
			stepName:     "step",
			want:         RetryPolicy{4, DefaultRetryBackoffMin, DefaultRetryBackoffMax, time.Hour, DefaultRetryMaxResumes, DefaultRetryMaxTimeouts},
		},
		{
			name:     "workflow overrides project",
			top:      "retry:\n  max_attempts: 4\n",
			wf:       "retry: {max_attempts: 6}",
			stepName: "plain",
			want:     RetryPolicy{6, DefaultRetryBackoffMin, DefaultRetryBackoffMax, DefaultRetryQuotaWait, DefaultRetryMaxResumes, DefaultRetryMaxTimeouts},
		},
		{
			name:     "step overrides workflow",
			top:      "retry:\n  max_attempts: 4\n",
			wf:       "retry: {max_attempts: 6}",
			step:     "retry: {max_attempts: 7}",
			stepName: "step",
			want:     RetryPolicy{7, DefaultRetryBackoffMin, DefaultRetryBackoffMax, DefaultRetryQuotaWait, DefaultRetryMaxResumes, DefaultRetryMaxTimeouts},
		},
		{
			name:     "per-field fall-through",
			top:      "retry:\n  quota_wait: 2h\n",
			wf:       "retry: {backoff_min: 10s}",
			step:     "retry: {max_attempts: 8}",
			stepName: "step",
			want:     RetryPolicy{8, 10 * time.Second, DefaultRetryBackoffMax, 2 * time.Hour, DefaultRetryMaxResumes, DefaultRetryMaxTimeouts},
		},
		{
			name:     "quota_wait zero",
			step:     `retry: {quota_wait: "0"}`,
			stepName: "step",
			want:     RetryPolicy{DefaultRetryMaxAttempts, DefaultRetryBackoffMin, DefaultRetryBackoffMax, 0, DefaultRetryMaxResumes, DefaultRetryMaxTimeouts},
		},
		{
			name:       "max_resumes global override",
			globalYaml: "retry:\n  max_resumes: 1\n",
			stepName:   "step",
			want:       RetryPolicy{DefaultRetryMaxAttempts, DefaultRetryBackoffMin, DefaultRetryBackoffMax, DefaultRetryQuotaWait, 1, DefaultRetryMaxTimeouts},
		},
		{
			name:     "max_resumes step overrides workflow and project",
			top:      "retry:\n  max_resumes: 5\n",
			wf:       "retry: {max_resumes: 4}",
			step:     "retry: {max_resumes: 2}",
			stepName: "step",
			want:     RetryPolicy{DefaultRetryMaxAttempts, DefaultRetryBackoffMin, DefaultRetryBackoffMax, DefaultRetryQuotaWait, 2, DefaultRetryMaxTimeouts},
		},
		{
			name:     "max_resumes workflow overrides project",
			top:      "retry:\n  max_resumes: 5\n",
			wf:       "retry: {max_resumes: 4}",
			stepName: "plain",
			want:     RetryPolicy{DefaultRetryMaxAttempts, DefaultRetryBackoffMin, DefaultRetryBackoffMax, DefaultRetryQuotaWait, 4, DefaultRetryMaxTimeouts},
		},
		{
			name:     "max_resumes zero at step wins over workflow",
			wf:       "retry: {max_resumes: 3}",
			step:     "retry: {max_resumes: 0}",
			stepName: "step",
			want:     RetryPolicy{DefaultRetryMaxAttempts, DefaultRetryBackoffMin, DefaultRetryBackoffMax, DefaultRetryQuotaWait, 0, DefaultRetryMaxTimeouts},
		},
		{
			name:       "max_resumes zero at step wins over global",
			globalYaml: "retry:\n  max_resumes: 3\n",
			step:       "retry: {max_resumes: 0}",
			stepName:   "step",
			want:       RetryPolicy{DefaultRetryMaxAttempts, DefaultRetryBackoffMin, DefaultRetryBackoffMax, DefaultRetryQuotaWait, 0, DefaultRetryMaxTimeouts},
		},
		{
			name:     "max_resumes branch resolves from its effective retry",
			group:    "retry: {max_resumes: 2}",
			stepName: "inherits",
			want:     RetryPolicy{DefaultRetryMaxAttempts, DefaultRetryBackoffMin, DefaultRetryBackoffMax, DefaultRetryQuotaWait, 2, DefaultRetryMaxTimeouts},
		},
		{
			name:     "branch inherits group",
			group:    "retry: {backoff_max: 1h}",
			stepName: "inherits",
			want:     RetryPolicy{DefaultRetryMaxAttempts, DefaultRetryBackoffMin, time.Hour, DefaultRetryQuotaWait, DefaultRetryMaxResumes, DefaultRetryMaxTimeouts},
		},
		{
			name:     "branch overrides group",
			group:    "retry: {backoff_max: 1h}",
			stepName: "own",
			want:     RetryPolicy{9, DefaultRetryBackoffMin, DefaultRetryBackoffMax, DefaultRetryQuotaWait, DefaultRetryMaxResumes, DefaultRetryMaxTimeouts},
		},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			_, homeDir, _ := writeGlobalConfigYaml(t, tt.globalYaml)
			if tt.globalSakYml != "" {
				writeGlobalSakusenYml(t, homeDir, tt.globalSakYml)
			}
			dir := retryProject(t, tt.top, tt.wf, tt.step, tt.group)
			cfg, err := LoadForProject(dir)
			if err != nil {
				t.Fatalf("LoadForProject: %v", err)
			}
			wf := cfg.GetTaskWorkflow("wf")
			if wf == nil {
				t.Fatal("workflow wf not found")
			}
			step := findRetryTestStep(t, wf, tt.stepName)
			if got := cfg.StepRetry(wf, &step); got != tt.want {
				t.Errorf("StepRetry = %+v, want %+v", got, tt.want)
			}
			if err := ValidateFile(filepath.Join(dir, ".sakusen.yml")); err != nil {
				t.Errorf("ValidateFile: %v", err)
			}
		})
	}
}

func findRetryTestStep(t *testing.T, wf *WorkflowConfig, name string) StepConfig {
	t.Helper()
	for i := range wf.Steps {
		if wf.Steps[i].Name == name {
			return wf.Steps[i]
		}
		for _, b := range wf.Steps[i].EffectiveBranches() {
			if b.Name == name {
				return b
			}
		}
	}
	t.Fatalf("step %q not found", name)
	return StepConfig{}
}

func TestRetryConfigValidationErrors(t *testing.T) {
	tests := []struct {
		name            string
		top, wf, step   string
		group           string
		wantErrContains string
	}{
		{name: "max_attempts zero", top: "retry:\n  max_attempts: 0\n", wantErrContains: "retry.max_attempts 0"},
		{name: "max_attempts negative", step: "retry: {max_attempts: -1}", wantErrContains: "retry.max_attempts -1"},
		{name: "backoff_min unparseable", wf: `retry: {backoff_min: "abc"}`, wantErrContains: `retry.backoff_min "abc"`},
		{name: "backoff_max negative", top: "retry:\n  backoff_max: -1s\n", wantErrContains: `retry.backoff_max "-1s"`},
		{name: "quota_wait unparseable", step: `retry: {quota_wait: "x"}`, wantErrContains: `retry.quota_wait "x"`},
		{name: "branch field invalid", group: "retry: {max_attempts: 0}", wantErrContains: "retry.max_attempts 0"},
		{name: "unknown key", step: "retry: {max_attempt: 3}", wantErrContains: "max_attempt"},
		{name: "max_resumes negative project", top: "retry:\n  max_resumes: -1\n", wantErrContains: "retry.max_resumes -1"},
		{name: "max_resumes negative step", step: "retry: {max_resumes: -2}", wantErrContains: "retry.max_resumes -2"},
		{name: "max_resumes negative branch", group: "retry: {max_resumes: -3}", wantErrContains: "retry.max_resumes -3"},
		{name: "max_resumes unknown key", step: "retry: {max_resume: 1}", wantErrContains: "max_resume"},
		{name: "max_timeouts negative project", top: "retry:\n  max_timeouts: -1\n", wantErrContains: "retry.max_timeouts -1"},
		{name: "max_timeouts negative workflow", wf: "retry: {max_timeouts: -2}", wantErrContains: "retry.max_timeouts -2"},
		{name: "max_timeouts negative step", step: "retry: {max_timeouts: -3}", wantErrContains: "retry.max_timeouts -3"},
		{name: "max_timeouts unknown key", step: "retry: {max_timeout: 1}", wantErrContains: "max_timeout"},
		{name: "project max below min", top: "retry:\n  backoff_min: 10m\n  backoff_max: 1m\n", wantErrContains: "backoff_max (1m0s) is less than backoff_min (10m0s)"},
		{name: "project min above default max", top: "retry:\n  backoff_min: 20m\n", wantErrContains: "backoff_max (15m0s) is less than backoff_min (20m0s)"},
		{name: "step max below min", step: "retry: {backoff_min: 10m, backoff_max: 1m}", wantErrContains: `workflow "wf" step "step"`},
		{name: "step min above workflow max", wf: "retry: {backoff_max: 1m}", step: "retry: {backoff_min: 10m}", wantErrContains: `workflow "wf" step "step"`},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			writeGlobalConfigYaml(t, "")
			dir := retryProject(t, tt.top, tt.wf, tt.step, tt.group)
			if _, err := LoadForProject(dir); err == nil || !strings.Contains(err.Error(), tt.wantErrContains) {
				t.Errorf("LoadForProject err = %v, want containing %q", err, tt.wantErrContains)
			}
			path := filepath.Join(dir, ".sakusen.yml")
			if err := ValidateFile(path); err == nil || !strings.Contains(err.Error(), tt.wantErrContains) {
				t.Errorf("ValidateFile err = %v, want containing %q", err, tt.wantErrContains)
			}
			if _, err := Diagnose(path); err == nil {
				t.Error("Diagnose: want error")
			}
		})
	}
}

// A global tier raising backoff_max lets a step's backoff_min exceed the
// built-in max.
func TestRetryConfigEffectiveCheckUsesMergedTiers(t *testing.T) {
	writeGlobalConfigYaml(t, "retry:\n  backoff_max: 1h\n")
	dir := retryProject(t, "", "", "retry: {backoff_min: 20m}", "")
	if _, err := LoadForProject(dir); err != nil {
		t.Fatalf("LoadForProject: %v", err)
	}
	if err := ValidateFile(filepath.Join(dir, ".sakusen.yml")); err != nil {
		t.Errorf("ValidateFile: %v", err)
	}
}

func TestRetryConfigGlobalInvalidFailsLoad(t *testing.T) {
	writeGlobalConfigYaml(t, "retry:\n  quota_wait: nope\n")
	if _, err := LoadForProject(writeProject(t, "max_workers: 2\n")); err == nil || !strings.Contains(err.Error(), "retry.quota_wait") {
		t.Errorf("LoadForProject err = %v, want retry.quota_wait error", err)
	}
}

func TestRetryConfigStepRetryNilSafe(t *testing.T) {
	writeGlobalConfigYaml(t, "retry:\n  max_attempts: 2\n")
	cfg, err := LoadForProject(writeProject(t, "retry:\n  backoff_min: 1s\n"))
	if err != nil {
		t.Fatalf("LoadForProject: %v", err)
	}
	want := RetryPolicy{2, time.Second, DefaultRetryBackoffMax, DefaultRetryQuotaWait, DefaultRetryMaxResumes, DefaultRetryMaxTimeouts}
	if got := cfg.StepRetry(nil, nil); got != want {
		t.Errorf("StepRetry(nil, nil) = %+v, want %+v", got, want)
	}
	if got := (&Config{}).StepRetry(nil, nil); got != DefaultRetryPolicy() {
		t.Errorf("zero Config StepRetry = %+v, want defaults", got)
	}
}

func TestRetryConfigGlobalNegativeMaxResumesFailsLoad(t *testing.T) {
	writeGlobalConfigYaml(t, "retry:\n  max_resumes: -1\n")
	if _, err := LoadForProject(writeProject(t, "max_workers: 2\n")); err == nil || !strings.Contains(err.Error(), "retry.max_resumes -1") {
		t.Errorf("LoadForProject err = %v, want retry.max_resumes error", err)
	}
}

func TestRetryConfigDefaultMaxResumes(t *testing.T) {
	if got := (&Config{}).StepRetry(nil, nil).MaxResumes; got != 3 {
		t.Errorf("zero Config MaxResumes = %d, want 3", got)
	}
	writeGlobalConfigYaml(t, "")
	cfg, err := LoadForProject(writeProject(t, "max_workers: 2\n"))
	if err != nil {
		t.Fatalf("LoadForProject: %v", err)
	}
	if got := cfg.StepRetry(nil, nil).MaxResumes; got != 3 {
		t.Errorf("loaded MaxResumes = %d, want 3", got)
	}
}

func TestRetryConfigMaxTimeoutsTiers(t *testing.T) {
	tests := []struct {
		name                     string
		globalYaml, globalSakYml string
		top, wf, step            string
		stepName                 string
		want                     int
	}{
		{name: "default", stepName: "step", want: 1},
		{name: "global config.yaml", globalYaml: "retry:\n  max_timeouts: 4\n", stepName: "step", want: 4},
		{name: "global sakusen.yml", globalSakYml: "retry:\n  max_timeouts: 5\n", stepName: "step", want: 5},
		{name: "project overrides global", globalYaml: "retry:\n  max_timeouts: 4\n", top: "retry:\n  max_timeouts: 3\n", stepName: "step", want: 3},
		{name: "workflow overrides project", top: "retry:\n  max_timeouts: 3\n", wf: "retry: {max_timeouts: 2}", stepName: "plain", want: 2},
		{name: "step overrides workflow", wf: "retry: {max_timeouts: 2}", step: "retry: {max_timeouts: 6}", stepName: "step", want: 6},
		{name: "explicit zero at step", globalYaml: "retry:\n  max_timeouts: 4\n", wf: "retry: {max_timeouts: 2}", step: "retry: {max_timeouts: 0}", stepName: "step", want: 0},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			_, homeDir, _ := writeGlobalConfigYaml(t, tt.globalYaml)
			if tt.globalSakYml != "" {
				writeGlobalSakusenYml(t, homeDir, tt.globalSakYml)
			}
			dir := retryProject(t, tt.top, tt.wf, tt.step, "")
			cfg, err := LoadForProject(dir)
			if err != nil {
				t.Fatalf("LoadForProject: %v", err)
			}
			wf := cfg.GetTaskWorkflow("wf")
			if wf == nil {
				t.Fatal("workflow wf not found")
			}
			step := findRetryTestStep(t, wf, tt.stepName)
			if got := cfg.StepRetry(wf, &step).MaxTimeouts; got != tt.want {
				t.Errorf("StepRetry.MaxTimeouts = %d, want %d", got, tt.want)
			}
		})
	}
}

func TestRetryConfigGlobalNegativeMaxTimeoutsFailsLoad(t *testing.T) {
	writeGlobalConfigYaml(t, "retry:\n  max_timeouts: -1\n")
	if _, err := LoadForProject(writeProject(t, "max_workers: 2\n")); err == nil || !strings.Contains(err.Error(), "retry.max_timeouts -1") {
		t.Errorf("LoadForProject err = %v, want retry.max_timeouts error", err)
	}
}
