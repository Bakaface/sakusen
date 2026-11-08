package config

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
)

const dynamicBaseConfig = `
on_complete: commit
agents:
  claude:
    command: claude
    variants:
      opus:
        env: {MODEL: opus}
      with-plugins:
        env: {PLUGINS: "1"}
      sonnet:
        env: {MODEL: sonnet}
  codex:
    command: codex
  pane:
    mode: tmux
    command: pane
agent_aliases:
  planner: claude:opus
workflows:
  - name: child
    steps:
      - {name: work, prompt: x}
  - name: merging-child
    on_complete: merge
    steps:
      - {name: work, prompt: x}
  - name: gated-child
    steps:
      - {name: gate, prompt: x, human: true}
  - name: pane-child
    agent: pane
    steps:
      - {name: work, prompt: x}
`

func dynamicBase(t *testing.T) *Config {
	t.Helper()
	return dynamicBaseFrom(t, dynamicBaseConfig)
}

func dynamicBaseFrom(t *testing.T, yml string) *Config {
	t.Helper()
	dir := t.TempDir()
	if err := os.WriteFile(filepath.Join(dir, ".sakusen.yml"), []byte(yml), 0o644); err != nil {
		t.Fatal(err)
	}
	cfg, err := LoadForProject(dir)
	if err != nil {
		t.Fatalf("LoadForProject: %v", err)
	}
	return cfg
}

func writePrompt(t *testing.T, cfg *Config, name, body string) {
	t.Helper()
	dir := filepath.Join(cfg.ProjectDir, ".sakusen", "prompts")
	if err := os.MkdirAll(dir, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(dir, name+".md"), []byte(body), 0o644); err != nil {
		t.Fatal(err)
	}
}

func TestParseDynamicWorkflow_SingleErrors(t *testing.T) {
	cases := []struct {
		name string
		yaml string
		kind string
		path string
		line int
		want string
	}{
		{"syntax", "steps: []\nfoo: bar: baz\n", "syntax", "", 2, "mapping values are not allowed"},
		{"multi document", "steps:\n  - {name: a, prompt: b}\n---\nsteps: []\n", "syntax", "", 3, "single YAML document"},
		{"empty", "", "syntax", "", 1, "empty"},
		{"comment only", "# nothing\n", "syntax", "", 1, "empty"},
		{"non mapping", "- a\n- b\n", "syntax", "", 1, "must be a mapping"},
		{"missing steps", "description: x\n", "missing_steps", "steps", 1, "at least one step"},
		{"empty steps", "steps: []\n", "missing_steps", "steps", 1, "at least one step"},
		{"name forbidden", "name: x\nsteps:\n  - {name: a, prompt: b}\n", "name_forbidden", "name", 1, "daemon assigns"},

		{"unknown top", "stepz: 1\nsteps:\n  - {name: a, prompt: b}\n", "unknown_field", "stepz", 1, `did you mean "steps"?`},
		{"unknown step", "steps:\n  - name: a\n    promt: b\n", "unknown_field", "steps[0].promt", 3, `did you mean "prompt"?`},
		{"unknown loop", "steps:\n  - name: a\n    loop:\n      goto: a\n      max_iterations: 2\n      exit_conditon: {command: x}\n", "unknown_field", "steps[0].loop.exit_conditon", 6, `did you mean "exit_condition"?`},
		{"unknown branch", "steps:\n  - name: g\n    parallel:\n      branches:\n        - name: b\n          bogus: 1\n", "unknown_field", "steps[0].parallel.branches[0].bogus", 6, "valid fields:"},
		{"unknown fanout", "steps:\n  - {name: a, prompt: b}\n  - name: f\n    fanout:\n      from: a\n      workflow: child\n      retrys: 1\n", "unknown_field", "steps[1].fanout.retrys", 7, `did you mean "retries"?`},
		{"unknown node", "steps:\n  - name: f\n    fanout:\n      workflow: child\n      nodes:\n        - name: n\n          input: x\n          need: [m]\n", "unknown_field", "steps[0].fanout.nodes[0].need", 8, `did you mean "needs"?`},
		{"unknown retry", "retry:\n  max_attempt: 2\nsteps:\n  - {name: a, prompt: b}\n", "unknown_field", "retry.max_attempt", 2, `did you mean "max_attempts"?`},
		{"unknown notify_if", "notifications:\n  notify_if:\n    step_context_nonempty: a\n    marker_x: y\nsteps:\n  - {name: a, prompt: b}\n", "unknown_field", "notifications.notify_if.marker_x", 4, "valid fields:"},

		{"removed tmux workflow", "tmux: true\nsteps:\n  - {name: a, prompt: b}\n", "removed_field", "tmux", 1, "workflow field `tmux` was removed"},
		{"removed print step", "steps:\n  - name: a\n    print: true\n", "removed_field", "steps[0].print", 3, "step field `print` was removed"},
		{"removed models", "steps:\n  - name: a\n    allowed_summarization_models: [x]\n", "removed_field", "steps[0].allowed_summarization_models", 3, "`allowed_summarization_models` was removed"},

		{"type integer", "steps:\n  - name: a\n    loop:\n      goto: a\n      max_iterations: abc\n", "invalid_type", "steps[0].loop.max_iterations", 5, `expected integer, got "abc"`},
		{"type loop scalar", "steps:\n  - name: a\n    loop: 3\n", "invalid_type", "steps[0].loop", 3, `expected a mapping, got "3"`},
		{"type steps", "steps: 3\n", "invalid_type", "steps", 1, "expected a list"},
		{"step entry list", "steps:\n  - [a]\n", "invalid_type", "steps[0]", 2, "expected a mapping, got a list"},
		{"duplicate key", "steps:\n  - {name: a, prompt: b}\nsteps: []\n", "syntax", "steps", 3, "duplicate key"},
		{"complex key", "steps:\n  - {name: a, prompt: b}\n? [x]\n: y\n", "unknown_field", "", 3, "plain field names"},
		{"name via merge", "<<: {name: x}\nsteps:\n  - {name: a, prompt: b}\n", "name_forbidden", "name", 1, "daemon assigns"},
		{"name via merge alias", "<<: [&m {name: x}, *m]\nsteps:\n  - {name: a, prompt: b}\n", "name_forbidden", "name", 1, "daemon assigns"},
		{"name literal and merged reported once", "name: x\n<<: {name: y}\nsteps:\n  - {name: a, prompt: b}\n", "name_forbidden", "name", 1, "daemon assigns"},
		{"sync paths unknown", "worktree-sync-paths: {lnk: [b]}\nsteps:\n  - {name: a, prompt: b}\n", "unknown_field", "worktree-sync-paths.lnk", 1, `did you mean "link"?`},
		{"sync paths scalar", "worktree-sync-paths: 3\nsteps:\n  - {name: a, prompt: b}\n", "invalid_type", "worktree-sync-paths", 1, "expected a mapping"},
		{"claude_command", "tmux-setup-command: '{{claude_command}}'\nsteps:\n  - {name: a, prompt: b}\n", "agent", "tmux-setup-command", 1, "tmux-setup-command: template variable"},
		{"parallel no branches", "steps:\n  - name: g\n    parallel:\n      require: 3\n      branches: []\n", "step", "steps[0].parallel.branches", 5, "at least one branch"},
		{"retry workflow to step", "retry:\n  backoff_min: 10m\nsteps:\n  - name: a\n    prompt: b\n    retry:\n      backoff_max: 1m\n", "retry", "steps[0].retry", 6, "is less than backoff_min"},
		{"retry branch", "steps:\n  - name: g\n    parallel:\n      branches:\n        - name: b\n          prompt: x\n          retry:\n            backoff_min: 10m\n            backoff_max: 1m\n", "retry", "steps[0].parallel.branches[0].retry", 7, "is less than backoff_min"},
		{"prompt summarizer", "summarizer_prompt: '{{prompt.nope}}'\nsteps:\n  - {name: a, prompt: b}\n", "prompt_include", "summarizer_prompt", 1, "nope"},
		{"prompt step summarization", "steps:\n  - name: a\n    summarization_prompt: '{{prompt.nope}}'\n", "prompt_include", "steps[0].summarization_prompt", 3, "nope"},
		{"prompt branch", "steps:\n  - name: g\n    parallel:\n      branches:\n        - name: b\n          prompt: '{{prompt.nope}}'\n", "prompt_include", "steps[0].parallel.branches[0].prompt", 6, "nope"},
		{"prompt branch summarization", "steps:\n  - name: g\n    parallel:\n      branches:\n        - name: b\n          prompt: x\n          summarization_prompt: '{{prompt.nope}}'\n", "prompt_include", "steps[0].parallel.branches[0].summarization_prompt", 7, "nope"},

		{"bare step ref", "steps:\n  - {name: a, prompt: b}\n  - planning\n", "step_ref", "steps[1]", 3, `"planning"`},
		{"branch bare ref", "steps:\n  - name: g\n    parallel:\n      branches:\n        - other\n", "step", "steps[0].parallel.branches[0]", 5, "must be an inline mapping"},

		{"pins both", "branch: x\ncheckout: y\nsteps:\n  - {name: a, prompt: b}\n", "pins", "checkout", 2, "cannot set both branch and checkout"},
		{"pins worktree", "worktree: false\ntarget: main\nsteps:\n  - {name: a, prompt: b}\n", "pins", "target", 2, "target cannot be set when worktree: false"},
		{"pins workdir", "workdir: ../x\nsteps:\n  - {name: a, prompt: b}\n", "pins", "workdir", 1, "must be a relative path"},

		{"loop goto suggestion", "steps:\n  - {name: build, prompt: b}\n  - name: c\n    prompt: d\n    loop: {goto: biuld, max_iterations: 2}\n", "loop", "steps[1].loop.goto", 5, `did you mean "build"?`},
		{"loop max", "steps:\n  - name: a\n    prompt: b\n    loop:\n      goto: a\n      max_iterations: 0\n", "loop", "steps[0].loop.max_iterations", 6, ">= 1"},
		{"loop exit ref", "steps:\n  - name: alpha\n    prompt: b\n    loop:\n      goto: alpha\n      max_iterations: 2\n      exit_condition:\n        step_context_empty: alpah\n", "loop", "steps[0].loop.exit_condition.step_context_empty", 8, `did you mean "alpha"?`},

		{"step strategy", "steps:\n  - name: a\n    summarization_strategy: last_mesage\n", "step", "steps[0].summarization_strategy", 3, `did you mean "last_message"?`},
		{"step missing name", "steps:\n  - prompt: b\n", "step", "steps[0].name", 2, "step 0 is missing a name"},
		{"step duplicate", "steps:\n  - {name: a, prompt: b}\n  - name: a\n    prompt: c\n", "step", "steps[1].name", 3, "duplicate step name"},
		{"parallel banned", "steps:\n  - name: g\n    prompt: x\n    parallel:\n      branches:\n        - {name: b, prompt: y}\n", "step", "steps[0].prompt", 3, "a parallel group cannot set prompt"},
		{"parallel require", "steps:\n  - name: g\n    parallel:\n      require: aall\n      branches:\n        - {name: b, prompt: y}\n", "step", "steps[0].parallel.require", 4, `did you mean "all"?`},
		{"fanout from", "steps:\n  - {name: src, prompt: b}\n  - name: f\n    fanout:\n      from: scr\n      workflow: child\n", "step", "steps[1].fanout.from", 5, `did you mean "src"?`},
		{"fanout merge", "steps:\n  - {name: a, prompt: b}\n  - name: f\n    fanout:\n      from: a\n      workflow: child\n      merge: parnt\n", "step", "steps[1].fanout.merge", 7, `did you mean "parent"?`},
		{"node needs", "steps:\n  - name: f\n    fanout:\n      workflow: child\n      nodes:\n        - {name: aa, input: x}\n        - name: bb\n          input: y\n          needs:\n            - ab\n", "step", "steps[0].fanout.nodes[1].needs[0]", 10, `did you mean "aa"?`},

		{"on_complete", "on_complete: mege\nsteps:\n  - {name: a, prompt: b}\n", "on_complete", "on_complete", 1, `did you mean "merge"?`},
		{"notifications", "notifications:\n  notify_if: {step_context_nonempty: alpah}\nsteps:\n  - {name: alpha, prompt: b}\n", "notifications", "notifications.notify_if.step_context_nonempty", 2, `did you mean "alpha"?`},
		{"retry field", "retry:\n  max_attempts: 0\nsteps:\n  - {name: a, prompt: b}\n", "retry", "retry.max_attempts", 2, "must be at least 1"},
		{"retry cross field", "steps:\n  - name: a\n    retry:\n      backoff_min: 10m\n      backoff_max: 1m\n", "retry", "steps[0].retry", 3, "backoff_max (1m0s) is less than backoff_min"},
		{"idle timeout", "steps:\n  - name: a\n    idle_timeout: soon\n", "step", "steps[0].idle_timeout", 3, "invalid idle_timeout"},

		{"modifier unknown", "agent: claude:turbo\nsteps:\n  - {name: a, prompt: b}\n", "agent", "agent", 1, `unknown modifier "turbo"`},
		{"modifier duplicate", "steps:\n  - name: a\n    agent: claude:opus:opus\n", "agent", "steps[0].agent", 3, `duplicate modifier "opus"`},
		{"modifier conflict", "steps:\n  - name: a\n    agent: claude:opus:sonnet\n", "agent", "steps[0].agent", 3, "both set env MODEL"},
		{"loop tmux", "steps:\n  - name: a\n    agent: pane\n    loop: {goto: a, max_iterations: 2}\n", "agent", "steps[0].loop", 4, "loop steps cannot use a tmux-mode agent"},
		{"explicit headless", "steps:\n  - name: a\n    agent: codex\n    advance: explicit\n", "agent", "steps[0].advance", 4, "requires a tmux-mode agent"},
		{"branch tmux", "steps:\n  - name: g\n    parallel:\n      branches:\n        - {name: b, prompt: x, agent: pane}\n", "agent", "steps[0].parallel.branches[0].agent", 5, "parallel branches cannot use a tmux-mode agent"},

		{"fanout unknown target", "steps:\n  - {name: a, prompt: b}\n  - name: f\n    fanout:\n      from: a\n      workflow: chlid\n", "fanout_target", "steps[1].fanout.workflow", 6, `did you mean "child"?`},
		{"fanout human child", "steps:\n  - {name: a, prompt: b}\n  - name: f\n    fanout:\n      from: a\n      workflow: gated-child\n", "fanout_target", "steps[1].fanout.workflow", 6, "cannot wait on a human gate"},
		{"fanout tmux child", "steps:\n  - {name: a, prompt: b}\n  - name: f\n    fanout:\n      from: a\n      workflow: pane-child\n", "agent", "steps[1].fanout.workflow", 6, "must run headless"},
		{"needed node not merging", "steps:\n  - name: f\n    fanout:\n      workflow: child\n      nodes:\n        - {name: aa, input: x}\n        - {name: bb, input: y, needs: [aa]}\n", "fanout_target", "steps[0].fanout.nodes[0].workflow", 6, "must have on_complete: merge"},
	}
	base := dynamicBase(t)
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			res := ParseDynamicWorkflow([]byte(tc.yaml), base)
			if res.Workflow != nil {
				t.Errorf("Workflow must be nil on errors")
			}
			if len(res.Errors) != 1 {
				t.Fatalf("want exactly 1 error, got %d: %v", len(res.Errors), res.Errors)
			}
			e := res.Errors[0]
			if e.Kind != tc.kind || e.Path != tc.path || e.Line != tc.line || !strings.Contains(e.Message, tc.want) {
				t.Errorf("got kind=%s path=%q line=%d msg=%q; want kind=%s path=%q line=%d containing %q",
					e.Kind, e.Path, e.Line, e.Message, tc.kind, tc.path, tc.line, tc.want)
			}
		})
	}
}

func TestParseDynamicWorkflow_RemovedFieldDoesNotAbort(t *testing.T) {
	res := ParseDynamicWorkflow([]byte("tmux: true\nbogus: 1\nsteps:\n  - name: a\n    print: true\n    agent: nope\n"), dynamicBase(t))
	var kinds []string
	for _, e := range res.Errors {
		kinds = append(kinds, e.Kind)
	}
	want := []string{"removed_field", "unknown_field", "removed_field", "unknown_agent"}
	if !reflect.DeepEqual(kinds, want) {
		t.Errorf("kinds = %v, want %v (%v)", kinds, want, res.Errors)
	}
}

func TestParseDynamicWorkflow_AgentRefsResolve(t *testing.T) {
	for _, ref := range []string{"claude", "claude:opus", "planner", "claude:opus:with-plugins", "claude:with-plugins:opus"} {
		t.Run(ref, func(t *testing.T) {
			base := dynamicBase(t)
			before, err := json.Marshal(base.Agents)
			if err != nil {
				t.Fatal(err)
			}
			res := ParseDynamicWorkflow(fmt.Appendf(nil, "agent: %s\nsteps:\n  - {name: a, prompt: b}\n", ref), base)
			if len(res.Errors) != 0 {
				t.Fatalf("unexpected errors: %v", res.Errors)
			}
			if strings.Count(ref, ":") == 2 {
				rec, ok := res.ComposedAgents["claude:opus:with-plugins"]
				if !ok || rec.Env["MODEL"] != "opus" || rec.Env["PLUGINS"] != "1" {
					t.Errorf("composed = %+v", res.ComposedAgents)
				}
			} else if len(res.ComposedAgents) != 0 {
				t.Errorf("unexpected composed agents: %v", res.ComposedAgents)
			}
			if after, _ := json.Marshal(base.Agents); string(after) != string(before) {
				t.Errorf("base.Agents was mutated:\n%s\n%s", before, after)
			}
			again := ParseDynamicWorkflow(fmt.Appendf(nil, "agent: %s\nsteps:\n  - {name: a, prompt: b}\n", ref), base)
			if !reflect.DeepEqual(again.ComposedAgents, res.ComposedAgents) {
				t.Errorf("second parse composed %v, first %v", again.ComposedAgents, res.ComposedAgents)
			}
		})
	}
}

func TestParseDynamicWorkflow_ComposedAgentsDoNotShareBaseEnv(t *testing.T) {
	base := dynamicBaseFrom(t, `
agents:
  claude:
    command: claude
    env: {BASE: "1"}
    variants:
      fast: {command: fast}
      quiet: {resume_command: resume}
`)
	res := ParseDynamicWorkflow([]byte("agent: claude:fast:quiet\nsteps:\n  - {name: a, prompt: b}\n"), base)
	if len(res.Errors) != 0 {
		t.Fatalf("unexpected: %v", res.Errors)
	}
	res.ComposedAgents["claude:fast:quiet"].Env["INJECTED"] = "x"
	if _, leaked := base.Agents["claude"].Env["INJECTED"]; leaked {
		t.Error("composed record shares its Env map with base")
	}
}

func TestParseDynamicWorkflow_UnknownAgentEmptyRegistry(t *testing.T) {
	t.Setenv("HOME", t.TempDir())
	t.Setenv("XDG_CONFIG_HOME", t.TempDir())
	res := ParseDynamicWorkflow([]byte("agent: claude\nsteps:\n  - {name: a, prompt: b}\n"), dynamicBaseFrom(t, "on_complete: commit\n"))
	if len(res.Errors) != 1 || res.Errors[0].Message != `unknown agent "claude"` {
		t.Errorf("got %v", res.Errors)
	}
}

func TestParseDynamicWorkflow_RetryInheritance(t *testing.T) {
	res := ParseDynamicWorkflow([]byte("retry:\n  backoff_max: 1m\nsteps:\n  - {name: a, prompt: b}\n"), dynamicBaseFrom(t, "retry:\n  backoff_min: 10m\n"))
	if len(res.Errors) != 1 || res.Errors[0].Kind != "retry" || res.Errors[0].Path != "retry" {
		t.Errorf("project to workflow: %v", res.Errors)
	}

	// The group's backoff_max must not constrain a branch with its own block.
	doc := "steps:\n  - name: g\n    retry: {backoff_max: 1m}\n    parallel:\n      branches:\n        - name: b\n          prompt: x\n          retry: {backoff_min: 5m}\n"
	if res := ParseDynamicWorkflow([]byte(doc), dynamicBase(t)); len(res.Errors) != 0 {
		t.Errorf("branch retry layered on its group: %v", res.Errors)
	}
}

func TestParseDynamicWorkflow_ClaudeCommandMessageHasNoWorkflowName(t *testing.T) {
	res := ParseDynamicWorkflow([]byte("tmux-setup-command: '{{claude_command}}'\nsteps:\n  - {name: a, prompt: b}\n"), dynamicBase(t))
	if len(res.Errors) != 1 || strings.Contains(res.Errors[0].Message, "workflow") {
		t.Errorf("got %v", res.Errors)
	}
}

func TestParseDynamicWorkflow_WorktreeSyncPathsShapes(t *testing.T) {
	for _, value := range []string{"[a]", "{copy: [a], link: [b]}"} {
		doc := "worktree-sync-paths: " + value + "\nsteps:\n  - {name: a, prompt: b}\n"
		if res := ParseDynamicWorkflow([]byte(doc), dynamicBase(t)); len(res.Errors) != 0 {
			t.Errorf("%s rejected: %v", value, res.Errors)
		}
	}
}

func TestParseDynamicWorkflow_SameLineSortsByPath(t *testing.T) {
	res := ParseDynamicWorkflow([]byte("steps:\n  - {name: a, zeta: 1, agent: nope}\n"), dynamicBase(t))
	if len(res.Errors) != 2 || res.Errors[0].Path != "steps[0].agent" || res.Errors[1].Path != "steps[0].zeta" {
		t.Errorf("got %v", res.Errors)
	}
}

func TestParseDynamicWorkflow_AliasAbuseIsAnError(t *testing.T) {
	t.Run("branch cycle keeps other errors", func(t *testing.T) {
		res := ParseDynamicWorkflow([]byte("bogus: 1\nsteps:\n  - &a\n    name: x\n    parallel:\n      branches:\n        - *a\n"), dynamicBase(t))
		if len(res.Errors) != 2 || res.Errors[0].Path != "bogus" {
			t.Fatalf("got %v", res.Errors)
		}
		e := res.Errors[1]
		if e.Kind != "syntax" || e.Path != "steps[0].parallel.branches[0]" || e.Line != 7 || !strings.Contains(e.Message, `anchor "a" contains itself`) {
			t.Errorf("got %+v", e)
		}
	})
	t.Run("merge cycle", func(t *testing.T) {
		res := ParseDynamicWorkflow([]byte("steps:\n  - &a\n    name: x\n    <<: *a\n"), dynamicBase(t))
		if len(res.Errors) != 1 || res.Errors[0].Path != "steps[0]" || res.Errors[0].Line != 4 || !strings.Contains(res.Errors[0].Message, "contains itself") {
			t.Errorf("got %v", res.Errors)
		}
	})
	t.Run("cycle under a rejected key is only that key's error", func(t *testing.T) {
		res := ParseDynamicWorkflow([]byte("bogus: &a [*a]\nsteps:\n  - {name: a, prompt: b}\n"), dynamicBase(t))
		if len(res.Errors) != 1 || res.Errors[0].Kind != "unknown_field" {
			t.Errorf("got %v", res.Errors)
		}
	})
	t.Run("exponential expansion", func(t *testing.T) {
		var doc strings.Builder
		doc.WriteString("steps:\n  - &a0 {name: x, prompt: y}\n")
		for i := 1; i <= 9; i++ {
			refs := strings.TrimSuffix(strings.Repeat(fmt.Sprintf("*a%d, ", i-1), 10), ", ")
			fmt.Fprintf(&doc, "  - &a%d {name: n%d, parallel: {branches: [%s]}}\n", i, i, refs)
		}
		res := ParseDynamicWorkflow([]byte(doc.String()), dynamicBase(t))
		if len(res.Errors) != 1 || res.Errors[0].Kind != "syntax" || !strings.Contains(res.Errors[0].Message, "aliases expand") {
			t.Errorf("got %v", res.Errors)
		}
	})
}

func TestParseDynamicWorkflow_UnknownAgentLevels(t *testing.T) {
	base := dynamicBaseFrom(t, `
agents:
  claude:
    command: claude
    variants:
      opus: {env: {M: o}}
  codex:
    command: codex
`)
	doc := `agent: claud
steps:
  - name: a
    agent: codx
  - name: g
    parallel:
      branches:
        - name: b
          prompt: x
          agent: claud
`
	res := ParseDynamicWorkflow([]byte(doc), base)
	want := []string{
		`agent (line 1): unknown agent "claud"; known: claude, claude:opus, codex`,
		`steps[0].agent (line 4): unknown agent "codx"; known: claude, claude:opus, codex`,
		`steps[1].parallel.branches[0].agent (line 10): unknown agent "claud"; known: claude, claude:opus, codex`,
	}
	var got []string
	for _, e := range res.Errors {
		got = append(got, e.Error())
	}
	if !reflect.DeepEqual(got, want) {
		t.Errorf("got:\n%s\nwant:\n%s", strings.Join(got, "\n"), strings.Join(want, "\n"))
	}
	if res.Errors[0].DidYouMean != "claude" {
		t.Errorf("DidYouMean = %q", res.Errors[0].DidYouMean)
	}
}

func TestParseDynamicWorkflow_PromptIncludes(t *testing.T) {
	base := dynamicBase(t)
	writePrompt(t, base, "shared-rules", "text")
	writePrompt(t, base, "nest", "{{prompt.shared-rules}}")

	res := ParseDynamicWorkflow([]byte("steps:\n  - name: a\n    prompt: |\n      {{prompt.shared-rule}} and {{prompt.other}}\n"), base)
	if len(res.Errors) != 2 {
		t.Fatalf("want both missing includes, got %v", res.Errors)
	}
	for _, e := range res.Errors {
		if e.Kind != "prompt_include" || e.Path != "steps[0].prompt" || e.Line != 3 {
			t.Errorf("unexpected error: %+v", e)
		}
	}
	if res.Errors[0].DidYouMean != "shared-rules" && res.Errors[1].DidYouMean != "shared-rules" {
		t.Errorf("no suggestion in %+v", res.Errors)
	}

	for name, tc := range map[string]struct{ doc, want string }{
		"malformed": {"steps:\n  - name: a\n    prompt: '{{prompt.bad name}}'\n", "invalid prompt include name"},
		"nested":    {"steps:\n  - name: a\n    prompt: '{{prompt.nest}}'\n", "one level deep"},
		"unclosed":  {"steps:\n  - name: a\n    prompt: '{{prompt.x'\n", "malformed prompt include"},
	} {
		t.Run(name, func(t *testing.T) {
			res := ParseDynamicWorkflow([]byte(tc.doc), base)
			if len(res.Errors) != 1 || !strings.Contains(res.Errors[0].Message, tc.want) {
				t.Errorf("got %v, want one containing %q", res.Errors, tc.want)
			}
		})
	}

	ok := ParseDynamicWorkflow([]byte("steps:\n  - name: a\n    prompt: '{{prompt.shared-rules}}'\n"), base)
	if len(ok.Errors) != 0 {
		t.Errorf("valid include rejected: %v", ok.Errors)
	}
}

func TestParseDynamicWorkflow_FanoutTargets(t *testing.T) {
	t.Run("hidden track target accepted", func(t *testing.T) {
		base := dynamicBase(t)
		dir := filepath.Join(base.ProjectDir, ".sakusen", "tracks", "sprint", "workflows")
		if err := os.MkdirAll(dir, 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(filepath.Join(dir, "job.yml"), []byte("steps:\n  - {name: w, prompt: x}\n"), 0o644); err != nil {
			t.Fatal(err)
		}
		reloaded, err := LoadForProject(base.ProjectDir)
		if err != nil {
			t.Fatal(err)
		}
		res := ParseDynamicWorkflow([]byte("steps:\n  - {name: a, prompt: b}\n  - name: f\n    fanout: {from: a, workflow: \"sprint:job\"}\n"), reloaded)
		if len(res.Errors) != 0 {
			t.Errorf("unexpected: %v", res.Errors)
		}
	})
	t.Run("global pool only rejected with hint", func(t *testing.T) {
		home := t.TempDir()
		t.Setenv("HOME", home)
		t.Setenv("XDG_CONFIG_HOME", t.TempDir())
		global := "workflows:\n  - name: pool-only\n    steps:\n      - {name: w, prompt: x}\n"
		if err := os.WriteFile(filepath.Join(home, ".sakusen.yml"), []byte(global), 0o644); err != nil {
			t.Fatal(err)
		}
		base := dynamicBaseFrom(t, dynamicBaseConfig)
		if findWorkflowByName(base, "pool-only") != nil {
			t.Fatal("an unreferenced global workflow must stay out of the project's list")
		}
		res := ParseDynamicWorkflow([]byte("steps:\n  - {name: a, prompt: b}\n  - name: f\n    fanout: {from: a, workflow: pool-only}\n"), base)
		if len(res.Errors) != 1 || res.Errors[0].Kind != "fanout_target" || !strings.Contains(res.Errors[0].Message, "global pool") {
			t.Errorf("got %v", res.Errors)
		}
	})
	t.Run("merging needed node accepted", func(t *testing.T) {
		res := ParseDynamicWorkflow([]byte("steps:\n  - name: f\n    fanout:\n      workflow: merging-child\n      nodes:\n        - {name: aa, input: x}\n        - {name: bb, input: y, needs: [aa]}\n"), dynamicBase(t))
		if len(res.Errors) != 0 {
			t.Errorf("unexpected: %v", res.Errors)
		}
	})
}

func TestParseDynamicWorkflow_AllowedAndNonFatal(t *testing.T) {
	base := dynamicBase(t)

	res := ParseDynamicWorkflow([]byte("steps:\n  - {name: gate, prompt: x, human: true}\n  - {name: chat, prompt: y, agent: pane, advance: explicit}\n"), base)
	if len(res.Errors) != 0 || res.Workflow == nil || res.Workflow.Name != "" || len(res.Workflow.Steps) != 2 {
		t.Fatalf("human/tmux steps: %+v", res)
	}

	res = ParseDynamicWorkflow([]byte("steps:\n  - {name: plan, prompt: x}\n  - name: b\n    prompt: '{{steps.pln.context}}'\n"), base)
	if len(res.Errors) != 0 || res.Workflow == nil || len(res.Diagnostics) != 1 {
		t.Fatalf("step ref: %+v", res)
	}
	d := res.Diagnostics[0]
	if d.Path != "steps[1].prompt" || d.Line != 4 || !strings.Contains(d.Message, `did you mean "plan"?`) {
		t.Errorf("diagnostic = %+v", d)
	}

	for name, tc := range map[string]struct {
		doc     string
		project string
	}{
		"workflow on_complete":  {"worktree: false\non_complete: merge\nsteps:\n  - {name: a, prompt: b}\n", dynamicBaseConfig},
		"inherited on_complete": {"worktree: false\nsteps:\n  - {name: a, prompt: b}\n", "on_complete: merge\n"},
	} {
		t.Run(name, func(t *testing.T) {
			res := ParseDynamicWorkflow([]byte(tc.doc), dynamicBaseFrom(t, tc.project))
			if len(res.Errors) != 0 || res.Workflow == nil || len(res.Diagnostics) != 1 {
				t.Fatalf("%+v", res)
			}
			if d := res.Diagnostics[0]; d.Path != "worktree" || d.Line != 1 || !strings.Contains(d.Message, "on_complete: merge") {
				t.Errorf("diagnostic = %+v", d)
			}
		})
	}
}

func TestParseDynamicWorkflow_MergeKeysAndAliases(t *testing.T) {
	doc := `steps:
  - &first
    name: a
    prompt: b
    retry: &r
      max_attempts: 2
  - <<: *first
    name: c
    retry: *r
`
	res := ParseDynamicWorkflow([]byte(doc), dynamicBase(t))
	if len(res.Errors) != 0 {
		t.Fatalf("unexpected: %v", res.Errors)
	}
	if got := res.Workflow.Steps[1]; got.Prompt != "b" || got.Name != "c" {
		t.Errorf("merged step = %+v", got)
	}

	bad := "steps:\n  - &first\n    name: a\n    bogus: 1\n  - <<: *first\n    name: c\n"
	res = ParseDynamicWorkflow([]byte(bad), dynamicBase(t))
	if len(res.Errors) != 1 || res.Errors[0].Path != "steps[0].bogus" {
		t.Errorf("merge-reported unknown: %v", res.Errors)
	}
}

func TestParseDynamicWorkflow_AllErrorsSortedWithLines(t *testing.T) {
	doc := `description: multi
stepz: 1
on_complete: nope
steps:
  - name: first
    prompt: x
    loop:
      goto: missing
      max_iterations: abc
  - name: first
    agent: claud
  - name: group
    parallel:
      require: bogus
      branches:
        - name: b1
          prompt: y
        - name: b2
          prompt: z
          agent: codexx
  - name: f
    fanout:
      from: nowhere
      workflow: nothing
`
	res := ParseDynamicWorkflow([]byte(doc), dynamicBase(t))
	type loc struct {
		path string
		line int
	}
	want := []loc{
		{"stepz", 2},
		{"on_complete", 3},
		{"steps[0].loop.goto", 8},
		{"steps[0].loop.max_iterations", 9},
		{"steps[1].name", 10},
		{"steps[1].agent", 11},
		{"steps[2].parallel.require", 14},
		{"steps[2].parallel.branches[1].agent", 20},
		{"steps[3].fanout.from", 23},
		{"steps[3].fanout.workflow", 24},
	}
	var got []loc
	for _, e := range res.Errors {
		got = append(got, loc{e.Path, e.Line})
	}
	if !reflect.DeepEqual(got, want) {
		t.Errorf("got  %v\nwant %v\nerrors: %v", got, want, res.Errors)
	}
	if res.Workflow != nil {
		t.Error("Workflow must be nil on errors")
	}

	again := ParseDynamicWorkflow([]byte(doc), dynamicBase(t))
	a, _ := json.Marshal(res.Errors)
	b, _ := json.Marshal(again.Errors)
	if string(a) != string(b) {
		t.Errorf("non-deterministic:\n%s\n%s", a, b)
	}
}

func TestWorkflowError_Rendering(t *testing.T) {
	if got := (WorkflowError{Path: "steps[0]", Line: 3, Message: "boom"}).Error(); got != "steps[0] (line 3): boom" {
		t.Errorf("got %q", got)
	}
	if got := (WorkflowError{Line: 3, Message: "boom"}).Error(); got != "line 3: boom" {
		t.Errorf("got %q", got)
	}
}

func TestClosestMatch(t *testing.T) {
	for _, tc := range []struct {
		value string
		cands []string
		want  string
	}{
		{"exit_conditon", []string{"exit_condition", "goto"}, "exit_condition"},
		{"CLAUD", []string{"claude"}, "claude"},
		{"xyzzy", []string{"claude"}, ""},
		{"ab", []string{"ad", "ac"}, "ac"},
		{"claude", []string{"claude", "claudf"}, ""},
	} {
		if got := closestMatch(tc.value, tc.cands); got != tc.want {
			t.Errorf("closestMatch(%q) = %q, want %q", tc.value, got, tc.want)
		}
	}
}

// With several failures, each public validator reports the one it checks first.
func TestValidators_ReturnFirstIssue(t *testing.T) {
	f := false
	bad := -1
	cases := []struct {
		name string
		run  func(*WorkflowConfig) error
		wf   WorkflowConfig
		want string
	}{
		{"pins", (*WorkflowConfig).ValidatePins,
			WorkflowConfig{Name: "w", Workdir: "/abs", Branch: "b", Checkout: "c", Worktree: &f},
			`workflow "w": workdir "/abs" must be a relative path inside the checkout`},
		{"pins fields", (*WorkflowConfig).ValidatePins,
			WorkflowConfig{Name: "w", Branch: "b", Checkout: "c", Worktree: &f},
			`workflow "w": cannot set both branch and checkout`},
		{"loops", (*WorkflowConfig).ValidateLoops,
			WorkflowConfig{Steps: []StepConfig{{Name: "a", Human: true, Loop: &LoopConfig{Goto: "zz"}}}},
			`step "a": loop goto references unknown step "zz"`},
		{"on_complete", (*WorkflowConfig).ValidateOnComplete,
			WorkflowConfig{OnComplete: "x"},
			`on_complete: invalid value "x" (must be "commit", "merge", or "none")`},
		{"steps retry first", (*WorkflowConfig).ValidateSteps,
			WorkflowConfig{Retry: &RetryConfig{MaxAttempts: &bad, BackoffMin: "x"}, IdleTimeout: "x", Steps: []StepConfig{{}}},
			`invalid retry.max_attempts -1: must be at least 1`},
		{"steps missing name", (*WorkflowConfig).ValidateSteps,
			WorkflowConfig{Steps: []StepConfig{{SummarizationStrategy: "x"}, {Advance: "y"}}},
			`step 0 is missing a name`},
		{"notifications", (*WorkflowConfig).ValidateNotifications,
			WorkflowConfig{Notifications: &NotificationOverrides{NotifyIf: &NotifyCondition{StepContextNonempty: "a", StepContextContains: "b"}}},
			"notifications.notify_if: set exactly one of `step_context_nonempty` or `step_context_contains`, not both"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			err := tc.run(&tc.wf)
			if err == nil || err.Error() != tc.want {
				t.Errorf("got %v, want %s", err, tc.want)
			}
		})
	}
}
