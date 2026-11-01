package config

import (
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"strings"
)

// promptIncludeOpen is the literal prefix of a {{prompt.<name>}} placeholder.
// Used for the cheap "does this string contain an include at all" test and for
// the nested-include check, which must also catch malformed names.
const promptIncludeOpen = "{{prompt."

// promptIncludePattern matches a {{prompt.<name>}} placeholder. The name is
// captured loosely (anything that isn't a brace) so a malformed name produces
// an explicit error instead of silently passing through — unlike the generic
// template pattern, an unresolved prompt include is never acceptable.
var promptIncludePattern = regexp.MustCompile(`\{\{prompt\.([^{}]*)\}\}`)

// promptGlobalPrefix marks the reserved {{prompt.global:<name>}} form. It is
// valid only inside a project-tier prompt file <name>.md, where it inlines the
// global passage of the same name, so a project shadow can extend a global
// passage instead of copying it. The inlined global passage counts as the one
// level of include: it may not contain {{prompt.*}} itself.
const promptGlobalPrefix = "global:"

// validPromptName matches the accepted {{prompt.<name>}} names: letters,
// digits, dashes and underscores. Kebab-case is the convention.
var validPromptName = regexp.MustCompile(`^[A-Za-z0-9_-]+$`)

// PromptDirs returns the ordered search roots for {{prompt.<name>}} includes:
// <projectDir>/.sakusen/prompts first, then ~/.sakusen/prompts. Mirrors the
// project-then-global precedence of workflow lookup, so a project can override
// a globally-shared passage by dropping a same-named file in its own tree.
// The global tier is always the last entry; ExpandPromptIncludes relies on it.
func PromptDirs(projectDir string) []string {
	var dirs []string
	if projectDir != "" {
		dirs = append(dirs, filepath.Join(projectDir, ".sakusen", "prompts"))
	}
	if globalDir, err := globalSakusenDir(); err == nil {
		global := filepath.Join(globalDir, "prompts")
		// Validating ~/.sakusen.yml itself makes both tiers the same
		// directory; listing it twice would only make error messages noisier.
		if len(dirs) == 0 || dirs[0] != global {
			dirs = append(dirs, global)
		}
	}
	return dirs
}

// ExpandPromptIncludes replaces every {{prompt.<name>}} placeholder in text
// with the contents of <name>.md, looked up in dirs (first hit wins). The
// substitution happens before any other template resolution, so an included
// passage may itself use {{task.*}}, {{steps.*}} and friends.
//
// dirs is ordered project tier(s) first; the last entry is the global tier.
//
// Includes are one level deep: an included file containing {{prompt.*}} is an
// error, not a recursion. The one exception is {{prompt.global:<name>}} inside
// a project-tier <name>.md, which inlines the global <name>.md. A missing file
// or a malformed name is an error too — a half-resolved prompt reaching an
// agent is the worst failure mode, so this never falls back to leaving the
// placeholder verbatim.
func ExpandPromptIncludes(text string, dirs []string) (string, error) {
	if !strings.Contains(text, promptIncludeOpen) {
		return text, nil
	}
	var firstErr error
	out := promptIncludePattern.ReplaceAllStringFunc(text, func(match string) string {
		if firstErr != nil {
			return match
		}
		name := match[len(promptIncludeOpen) : len(match)-len("}}")]
		if globalName, ok := strings.CutPrefix(name, promptGlobalPrefix); ok {
			firstErr = fmt.Errorf("{{prompt.%s}} is only valid inside a project-tier prompt file (<project>/.sakusen/prompts/%s.md)", name, globalName)
			return match
		}
		body, path, fromGlobal, err := loadPromptInclude(name, dirs)
		if err != nil {
			firstErr = err
			return match
		}
		if !strings.Contains(body, promptIncludeOpen) {
			return body
		}
		if fromGlobal {
			if strings.Contains(body, promptIncludeOpen+promptGlobalPrefix) {
				firstErr = fmt.Errorf("prompt include %q: {{prompt.%s...}} is only valid in project-tier prompt files, not in the global-tier %s", name, promptGlobalPrefix, path)
			} else {
				firstErr = nestedIncludeError(name)
			}
			return match
		}
		body, err = expandGlobalIncludes(name, path, body, dirs[len(dirs)-1])
		if err != nil {
			firstErr = err
			return match
		}
		return body
	})
	if firstErr != nil {
		return "", firstErr
	}
	// A leftover placeholder means the pattern didn't match a "{{prompt."
	// occurrence — e.g. an unterminated or brace-containing form. Reject it
	// rather than shipping it to an agent.
	if strings.Contains(out, promptIncludeOpen) {
		return "", fmt.Errorf("malformed prompt include near %q", promptIncludeOpen)
	}
	return out, nil
}

// nestedIncludeError reports an included file that tries to include another.
func nestedIncludeError(name string) error {
	return fmt.Errorf("prompt include %q: included files must not contain {{prompt.*}} placeholders (includes are one level deep)", name)
}

// expandGlobalIncludes replaces each {{prompt.global:<name>}} in body, the
// project-tier file <name>.md at path, with <globalDir>/<name>.md. Any other
// {{prompt.*}} left in body is a nested include.
func expandGlobalIncludes(name, path, body, globalDir string) (string, error) {
	var firstErr error
	out := promptIncludePattern.ReplaceAllStringFunc(body, func(match string) string {
		if firstErr != nil {
			return match
		}
		inner := match[len(promptIncludeOpen) : len(match)-len("}}")]
		globalName, ok := strings.CutPrefix(inner, promptGlobalPrefix)
		if !ok {
			return match
		}
		if err := checkPromptName(globalName, inner, " in "+path); err != nil {
			firstErr = err
			return match
		}
		if globalName != name {
			firstErr = fmt.Errorf("{{prompt.%s}} in %s must name its own file ({{prompt.%s%s}})", inner, path, promptGlobalPrefix, name)
			return match
		}
		globalPath := filepath.Join(globalDir, globalName+".md")
		globalBody, found, err := readPromptFile(globalPath)
		if err != nil {
			firstErr = err
			return match
		}
		if !found {
			firstErr = fmt.Errorf("prompt include {{prompt.%s}} (in %s) not found (searched: %s)", inner, path, globalPath)
			return match
		}
		if strings.Contains(globalBody, promptIncludeOpen) {
			firstErr = fmt.Errorf("prompt include {{prompt.%s}} (in %s): %s must not contain {{prompt.*}} placeholders (includes are one level deep)", inner, path, globalPath)
			return match
		}
		return globalBody
	})
	if firstErr != nil {
		return "", firstErr
	}
	if strings.Contains(out, promptIncludeOpen) {
		return "", nestedIncludeError(name)
	}
	return out, nil
}

// loadPromptInclude reads <name>.md from the first dir that has it and reports
// its path and whether it came from the global (last) tier.
func loadPromptInclude(name string, dirs []string) (body, path string, fromGlobal bool, err error) {
	if err := checkPromptName(name, name, ""); err != nil {
		return "", "", false, err
	}
	searched := make([]string, 0, len(dirs))
	for i, dir := range dirs {
		path := filepath.Join(dir, name+".md")
		searched = append(searched, path)
		body, found, err := readPromptFile(path)
		if err != nil {
			return "", "", false, err
		}
		if found {
			return body, path, i == len(dirs)-1, nil
		}
	}
	return "", "", false, fmt.Errorf("prompt include {{prompt.%s}} not found (searched: %s)", name, strings.Join(searched, ", "))
}

// checkPromptName rejects a name outside validPromptName. placeholder is the
// text between "{{prompt." and "}}"; where, if set, locates the placeholder.
func checkPromptName(name, placeholder, where string) error {
	if !validPromptName.MatchString(name) {
		return fmt.Errorf("invalid prompt include name %q in {{prompt.%s}}%s (letters, digits, dashes and underscores only)", name, placeholder, where)
	}
	return nil
}

// readPromptFile reads a prompt file, stripping a single trailing newline so an
// inline `Foo {{prompt.x}} bar` doesn't inject a stray blank line. Other
// leading/trailing whitespace is preserved. A missing file is not an error.
func readPromptFile(path string) (body string, found bool, err error) {
	data, err := os.ReadFile(path)
	if err != nil {
		if os.IsNotExist(err) {
			return "", false, nil
		}
		return "", false, fmt.Errorf("read %s: %w", path, err)
	}
	return strings.TrimSuffix(string(data), "\n"), true, nil
}

// validatePromptIncludes resolves every {{prompt.<name>}} placeholder reachable
// from the resolved config and reports the first failure, naming the workflow,
// step and field so the fix is obvious. Expansion is deliberately NOT persisted
// onto the config: the engine re-reads the files at step-launch time (like
// track context), so editing a shared passage takes effect without a reload.
func validatePromptIncludes(cfg *Config, dirs []string) error {
	check := func(text, where string) error {
		if !strings.Contains(text, promptIncludeOpen) {
			return nil
		}
		if _, err := ExpandPromptIncludes(text, dirs); err != nil {
			return fmt.Errorf("%s: %w", where, err)
		}
		return nil
	}

	if cfg.MergeConflicts.Prompt != "" {
		if err := check(cfg.MergeConflicts.Prompt, "merge_conflicts.prompt"); err != nil {
			return err
		}
	}
	for i := range cfg.Workflows {
		wf := &cfg.Workflows[i]
		if err := check(wf.SummarizerPrompt, fmt.Sprintf("workflow %q: summarizer_prompt", wf.Name)); err != nil {
			return err
		}
		for j := range wf.Steps {
			s := &wf.Steps[j]
			if err := check(s.Prompt, fmt.Sprintf("workflow %q: step %q: prompt", wf.Name, s.Name)); err != nil {
				return err
			}
			if err := check(s.SummarizationPrompt, fmt.Sprintf("workflow %q: step %q: summarization_prompt", wf.Name, s.Name)); err != nil {
				return err
			}
			if !s.IsParallel() {
				continue
			}
			for k := range s.Parallel.Branches {
				b := &s.Parallel.Branches[k]
				if err := check(b.Prompt, fmt.Sprintf("workflow %q: step %q: branch %q: prompt", wf.Name, s.Name, b.Name)); err != nil {
					return err
				}
				if err := check(b.SummarizationPrompt, fmt.Sprintf("workflow %q: step %q: branch %q: summarization_prompt", wf.Name, s.Name, b.Name)); err != nil {
					return err
				}
			}
		}
	}
	return nil
}
