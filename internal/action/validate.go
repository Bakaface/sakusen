package action

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"

	"github.com/Bakaface/sakusen/internal/config"
)

type ValidateArgs struct {
	Path     string // empty == cwd/.sakusen.yml
	FileOnly bool   // skip merging the global tier (config.DiagnoseFileOnly)
	Workflow string // dynamic workflow YAML to dry-run instead of a config file
}

func (a ValidateArgs) Validate() error {
	// Resolution happens in RunValidate so a bare "validate" works in the CLI.
	return nil
}

// RunValidate resolves the .sakusen.yml path and runs config.Diagnose (or
// config.DiagnoseFileOnly when FileOnly is set), or dry-runs the dynamic
// workflow file when Workflow is set. Unlike every other action
// this verb does no client call — it goes straight at the local filesystem so
// it works without a running daemon.
func RunValidate(ctx Ctx, args ValidateArgs) (Result, error) {
	if args.Workflow != "" {
		return runValidateWorkflow(args.Workflow)
	}
	path, err := resolveConfigPath(args.Path)
	if err != nil {
		return Result{}, err
	}
	diagnose := config.Diagnose
	if args.FileOnly {
		diagnose = config.DiagnoseFileOnly
	}
	diagnostics, err := diagnose(path)
	if err != nil {
		return Result{}, fmt.Errorf("%s: %w", path, err)
	}
	var b strings.Builder
	for _, d := range diagnostics {
		fmt.Fprintf(&b, "%s: %s: %s\n", path, d.Severity, d.Message)
	}
	fmt.Fprintf(&b, "%s is valid", path)
	return Result{Message: b.String()}, nil
}

// runValidateWorkflow dry-runs a dynamic workflow file against the merged
// config of the project containing the current directory.
func runValidateWorkflow(file string) (Result, error) {
	data, err := os.ReadFile(file)
	if err != nil {
		return Result{}, fmt.Errorf("read workflow file: %w", err)
	}
	base, err := config.Load()
	if err != nil {
		return Result{}, fmt.Errorf("load config: %w", err)
	}
	res := config.ParseDynamicWorkflow(data, base)
	var b strings.Builder
	for _, d := range res.Diagnostics {
		fmt.Fprintf(&b, "%s: warning: %s\n", file, d.Located())
	}
	if len(res.Errors) > 0 {
		for _, e := range res.Errors {
			fmt.Fprintf(&b, "%s: error: %s\n", file, e.Error())
		}
		fmt.Fprintf(&b, "%s: %d error(s)", file, len(res.Errors))
		return Result{}, errors.New(b.String())
	}
	fmt.Fprintf(&b, "%s is valid", file)
	return Result{Message: b.String()}, nil
}

func resolveConfigPath(p string) (string, error) {
	if p != "" {
		abs, err := filepath.Abs(p)
		if err != nil {
			return "", err
		}
		if _, err := os.Stat(abs); err != nil {
			return "", fmt.Errorf("config file not found: %s", abs)
		}
		return abs, nil
	}
	cwd, err := os.Getwd()
	if err != nil {
		return "", err
	}
	candidate := filepath.Join(cwd, ".sakusen.yml")
	if _, err := os.Stat(candidate); err != nil {
		return "", fmt.Errorf("no .sakusen.yml found in %s — pass a path explicitly", cwd)
	}
	return candidate, nil
}

func init() {
	Registry["validate"] = Action{
		ID:   "validate",
		Help: "Validate a .sakusen.yml configuration file",
		Run: func(ctx Ctx, a Args) (Result, error) {
			return RunValidate(ctx, a.(ValidateArgs))
		},
		Parse: func(raw string) (Args, error) {
			return ValidateArgs{Path: strings.TrimSpace(raw)}, nil
		},
	}
}
