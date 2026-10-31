package config

import (
	"path/filepath"
	"testing"
)

func TestGitCheckpointCommitsDefaultsTrueAndMergesPerTier(t *testing.T) {
	_, homeDir, _ := writeGlobalConfigYaml(t, "")

	cfg, err := LoadForProject(writeProject(t, "max_workers: 2\n"))
	if err != nil {
		t.Fatalf("LoadForProject: %v", err)
	}
	if !cfg.GitCheckpointCommits {
		t.Error("GitCheckpointCommits = false, want default true")
	}

	writeGlobalSakusenYml(t, homeDir, "git:\n  checkpoint_commits: false\n")
	cfg, err = LoadForProject(writeProject(t, "max_workers: 2\n"))
	if err != nil {
		t.Fatalf("LoadForProject: %v", err)
	}
	if cfg.GitCheckpointCommits {
		t.Error("GitCheckpointCommits = true, want false inherited from the global tier")
	}

	projectDir := writeProject(t, "git:\n  checkpoint_commits: true\n")
	cfg, err = LoadForProject(projectDir)
	if err != nil {
		t.Fatalf("LoadForProject: %v", err)
	}
	if !cfg.GitCheckpointCommits {
		t.Error("GitCheckpointCommits = false, want project's explicit true to win")
	}
	if err := ValidateFile(filepath.Join(projectDir, ".sakusen.yml")); err != nil {
		t.Errorf("checkpoint_commits must validate, got %v", err)
	}

	writeGlobalSakusenYml(t, homeDir, "")
	cfg, err = LoadForProject(writeProject(t, "git:\n  checkpoint_commits: false\n"))
	if err != nil {
		t.Fatalf("LoadForProject: %v", err)
	}
	if cfg.GitCheckpointCommits {
		t.Error("GitCheckpointCommits = true, want project's false")
	}
}
