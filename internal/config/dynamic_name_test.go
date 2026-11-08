package config

import "testing"

func TestEffectiveOnComplete_MissingDynamicWorkflowIsNone(t *testing.T) {
	cfg := &Config{OnComplete: "merge"}
	if got := cfg.EffectiveOnComplete("dynamic:9"); got != "none" {
		t.Errorf("missing dynamic workflow = %q, want none", got)
	}
	if got := cfg.EffectiveOnComplete("not-dynamic"); got != "merge" {
		t.Errorf("unknown named workflow = %q, want the project value", got)
	}
}

func TestEffectiveOnComplete_InjectedDynamicWorkflowUsesItsOwn(t *testing.T) {
	cfg := &Config{OnComplete: "merge", Workflows: []WorkflowConfig{{Name: "dynamic:9", OnComplete: "commit"}}}
	if got := cfg.EffectiveOnComplete("dynamic:9"); got != "commit" {
		t.Errorf("got %q, want commit", got)
	}
}
