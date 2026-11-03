package config

import (
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestGitVerifyDefaults(t *testing.T) {
	writeGlobalConfigYaml(t, "")

	cfg, err := LoadForProject(writeProject(t, "max_workers: 2\n"))
	if err != nil {
		t.Fatalf("LoadForProject: %v", err)
	}
	if cfg.Git.VerifyCommand != "" {
		t.Errorf("Git.VerifyCommand = %q, want empty", cfg.Git.VerifyCommand)
	}
	if cfg.GitVerifyTimeout != DefaultGitVerifyTimeout {
		t.Errorf("GitVerifyTimeout = %v, want %v", cfg.GitVerifyTimeout, DefaultGitVerifyTimeout)
	}
}

func TestGitVerifyParses(t *testing.T) {
	writeGlobalConfigYaml(t, "")

	projectDir := writeProject(t, "git:\n  verify_command: mise run check\n  verify_timeout: 20m\n")
	cfg, err := LoadForProject(projectDir)
	if err != nil {
		t.Fatalf("LoadForProject: %v", err)
	}
	if cfg.Git.VerifyCommand != "mise run check" {
		t.Errorf("Git.VerifyCommand = %q, want %q", cfg.Git.VerifyCommand, "mise run check")
	}
	if cfg.GitVerifyTimeout != 20*time.Minute {
		t.Errorf("GitVerifyTimeout = %v, want 20m", cfg.GitVerifyTimeout)
	}
	if err := ValidateFile(filepath.Join(projectDir, ".sakusen.yml")); err != nil {
		t.Errorf("git verify keys must validate, got %v", err)
	}
}

// Per key, like the other git: keys: the project overrides what it sets and
// inherits the rest from ~/.sakusen.yml.
func TestGitVerifyTierOverride(t *testing.T) {
	_, homeDir, _ := writeGlobalConfigYaml(t, "")
	writeGlobalSakusenYml(t, homeDir, "git:\n  verify_command: make test\n  verify_timeout: 1h\n")

	cfg, err := LoadForProject(writeProject(t, "git:\n  verify_command: mise run check\n"))
	if err != nil {
		t.Fatalf("LoadForProject: %v", err)
	}
	if cfg.Git.VerifyCommand != "mise run check" {
		t.Errorf("Git.VerifyCommand = %q, want project value", cfg.Git.VerifyCommand)
	}
	if cfg.GitVerifyTimeout != time.Hour {
		t.Errorf("GitVerifyTimeout = %v, want 1h inherited", cfg.GitVerifyTimeout)
	}

	cfg, err = LoadForProject(writeProject(t, "git:\n  verify_timeout: 0\n"))
	if err != nil {
		t.Fatalf("LoadForProject: %v", err)
	}
	if cfg.Git.VerifyCommand != "make test" {
		t.Errorf("Git.VerifyCommand = %q, want inherited %q", cfg.Git.VerifyCommand, "make test")
	}
	if cfg.GitVerifyTimeout != 0 {
		t.Errorf("GitVerifyTimeout = %v, want 0 from project", cfg.GitVerifyTimeout)
	}
}

func TestGitVerifyTimeoutInvalidFailsLoad(t *testing.T) {
	for _, value := range []string{"soon", "-1m"} {
		t.Run(value, func(t *testing.T) {
			writeGlobalConfigYaml(t, "")
			projectDir := writeProject(t, "git:\n  verify_timeout: "+value+"\n")

			if _, err := LoadForProject(projectDir); err == nil || !strings.Contains(err.Error(), "verify_timeout") {
				t.Errorf("LoadForProject error = %v, want it to mention verify_timeout", err)
			}
			if err := ValidateFile(filepath.Join(projectDir, ".sakusen.yml")); err == nil || !strings.Contains(err.Error(), "verify_timeout") {
				t.Errorf("ValidateFile error = %v, want it to mention verify_timeout", err)
			}
		})
	}
}

func TestGitVerifyParentMergesDefaultsTrueAndMergesPerTier(t *testing.T) {
	_, homeDir, _ := writeGlobalConfigYaml(t, "")

	cfg, err := LoadForProject(writeProject(t, "max_workers: 2\n"))
	if err != nil {
		t.Fatalf("LoadForProject: %v", err)
	}
	if !cfg.GitVerifyParentMerges {
		t.Error("GitVerifyParentMerges = false, want default true")
	}

	writeGlobalSakusenYml(t, homeDir, "git:\n  verify_parent_merges: false\n")
	cfg, err = LoadForProject(writeProject(t, "git:\n  verify_command: make test\n"))
	if err != nil {
		t.Fatalf("LoadForProject: %v", err)
	}
	if cfg.GitVerifyParentMerges {
		t.Error("GitVerifyParentMerges = true, want false inherited from the global tier")
	}

	projectDir := writeProject(t, "git:\n  verify_parent_merges: true\n")
	cfg, err = LoadForProject(projectDir)
	if err != nil {
		t.Fatalf("LoadForProject: %v", err)
	}
	if !cfg.GitVerifyParentMerges {
		t.Error("GitVerifyParentMerges = false, want project's explicit true to win")
	}
	if err := ValidateFile(filepath.Join(projectDir, ".sakusen.yml")); err != nil {
		t.Errorf("verify_parent_merges must validate, got %v", err)
	}
}

func TestGitVerifyRetriesDefaultsAndMergesPerTier(t *testing.T) {
	_, homeDir, _ := writeGlobalConfigYaml(t, "")

	cfg, err := LoadForProject(writeProject(t, "max_workers: 2\n"))
	if err != nil {
		t.Fatalf("LoadForProject: %v", err)
	}
	if cfg.GitVerifyRetries != 0 {
		t.Errorf("GitVerifyRetries = %d, want default 0", cfg.GitVerifyRetries)
	}

	projectDir := writeProject(t, "git:\n  verify_retries: 2\n")
	cfg, err = LoadForProject(projectDir)
	if err != nil {
		t.Fatalf("LoadForProject: %v", err)
	}
	if cfg.GitVerifyRetries != 2 {
		t.Errorf("GitVerifyRetries = %d, want 2", cfg.GitVerifyRetries)
	}
	if err := ValidateFile(filepath.Join(projectDir, ".sakusen.yml")); err != nil {
		t.Errorf("verify_retries must validate, got %v", err)
	}

	writeGlobalSakusenYml(t, homeDir, "git:\n  verify_retries: 2\n")
	cfg, err = LoadForProject(writeProject(t, "git:\n  verify_command: make test\n"))
	if err != nil {
		t.Fatalf("LoadForProject: %v", err)
	}
	if cfg.GitVerifyRetries != 2 {
		t.Errorf("GitVerifyRetries = %d, want 2 inherited from the global tier", cfg.GitVerifyRetries)
	}

	cfg, err = LoadForProject(writeProject(t, "git:\n  verify_retries: 0\n"))
	if err != nil {
		t.Fatalf("LoadForProject: %v", err)
	}
	if cfg.GitVerifyRetries != 0 {
		t.Errorf("GitVerifyRetries = %d, want project's explicit 0 to win", cfg.GitVerifyRetries)
	}
}

func TestGitVerifyRetriesNegativeFailsLoad(t *testing.T) {
	writeGlobalConfigYaml(t, "")
	projectDir := writeProject(t, "git:\n  verify_retries: -1\n")

	if _, err := LoadForProject(projectDir); err == nil || !strings.Contains(err.Error(), "verify_retries") {
		t.Errorf("LoadForProject error = %v, want it to mention verify_retries", err)
	}
	if err := ValidateFile(filepath.Join(projectDir, ".sakusen.yml")); err == nil || !strings.Contains(err.Error(), "verify_retries") {
		t.Errorf("ValidateFile error = %v, want it to mention verify_retries", err)
	}
}

func TestGitVerifyOnFailureDefaultsAndMergesPerTier(t *testing.T) {
	_, homeDir, _ := writeGlobalConfigYaml(t, "")

	cfg, err := LoadForProject(writeProject(t, "max_workers: 2\n"))
	if err != nil {
		t.Fatalf("LoadForProject: %v", err)
	}
	if got := cfg.EffectiveGitVerifyOnFailure(); got != GitVerifyOnFailureBlock {
		t.Errorf("EffectiveGitVerifyOnFailure() = %q, want %q", got, GitVerifyOnFailureBlock)
	}
	if got := cfg.EffectiveGitVerifyFixPriority(); got != "high" {
		t.Errorf("EffectiveGitVerifyFixPriority() = %q, want high", got)
	}

	projectDir := writeProject(t, "git:\n  verify_on_failure: fix_task\n  verify_fix_priority: urgent\n")
	cfg, err = LoadForProject(projectDir)
	if err != nil {
		t.Fatalf("LoadForProject: %v", err)
	}
	if got := cfg.EffectiveGitVerifyOnFailure(); got != GitVerifyOnFailureFixTask {
		t.Errorf("EffectiveGitVerifyOnFailure() = %q, want fix_task", got)
	}
	if got := cfg.EffectiveGitVerifyFixPriority(); got != "urgent" {
		t.Errorf("EffectiveGitVerifyFixPriority() = %q, want urgent", got)
	}
	if err := ValidateFile(filepath.Join(projectDir, ".sakusen.yml")); err != nil {
		t.Errorf("verify_on_failure keys must validate, got %v", err)
	}

	writeGlobalSakusenYml(t, homeDir, "git:\n  verify_on_failure: ignore\n  verify_fix_priority: low\n")
	cfg, err = LoadForProject(writeProject(t, "git:\n  verify_on_failure: fix_task\n"))
	if err != nil {
		t.Fatalf("LoadForProject: %v", err)
	}
	if got := cfg.EffectiveGitVerifyOnFailure(); got != GitVerifyOnFailureFixTask {
		t.Errorf("EffectiveGitVerifyOnFailure() = %q, want the project's fix_task to win", got)
	}
	if got := cfg.EffectiveGitVerifyFixPriority(); got != "low" {
		t.Errorf("EffectiveGitVerifyFixPriority() = %q, want low inherited from the global tier", got)
	}
}

func TestGitVerifyOnFailureInvalidValuesFailLoad(t *testing.T) {
	for _, tc := range []struct{ yml, key string }{
		{"git:\n  verify_on_failure: skip\n", "verify_on_failure"},
		{"git:\n  verify_fix_priority: critical\n", "verify_fix_priority"},
	} {
		t.Run(tc.key, func(t *testing.T) {
			writeGlobalConfigYaml(t, "")
			projectDir := writeProject(t, tc.yml)
			if _, err := LoadForProject(projectDir); err == nil || !strings.Contains(err.Error(), tc.key) {
				t.Errorf("LoadForProject error = %v, want it to mention %s", err, tc.key)
			}
			if err := ValidateFile(filepath.Join(projectDir, ".sakusen.yml")); err == nil || !strings.Contains(err.Error(), tc.key) {
				t.Errorf("ValidateFile error = %v, want it to mention %s", err, tc.key)
			}
		})
	}
}

func TestGitVerifyFixWorkflowMustExist(t *testing.T) {
	writeGlobalConfigYaml(t, "")
	if _, err := LoadForProject(writeProject(t, "git:\n  verify_fix_workflow: nope\n")); err == nil || !strings.Contains(err.Error(), `git.verify_fix_workflow "nope" is not defined`) {
		t.Errorf("LoadForProject error = %v, want an undefined verify_fix_workflow", err)
	}

	cfg, err := LoadForProject(writeProject(t, "git:\n  verify_fix_workflow: fixer\nworkflows:\n  - name: fixer\n    steps:\n      - name: fix\n        prompt: fix it\n"))
	if err != nil {
		t.Fatalf("LoadForProject: %v", err)
	}
	if cfg.Git.VerifyFixWorkflow != "fixer" {
		t.Errorf("Git.VerifyFixWorkflow = %q, want fixer", cfg.Git.VerifyFixWorkflow)
	}
}

func TestGitVerifyFixWorkflowFromGlobalTier(t *testing.T) {
	_, homeDir, _ := writeGlobalConfigYaml(t, "")
	writeGlobalSakusenYml(t, homeDir, "workflows:\n  - name: global-fixer\n    steps:\n      - name: fix\n        prompt: fix it\n")
	cfg, err := LoadForProject(writeProject(t, "git:\n  verify_fix_workflow: global-fixer\n"))
	if err != nil {
		t.Fatalf("LoadForProject: %v", err)
	}
	if cfg.GetTaskWorkflow(cfg.Git.VerifyFixWorkflow) == nil {
		t.Errorf("verify_fix_workflow %q does not resolve", cfg.Git.VerifyFixWorkflow)
	}
}
