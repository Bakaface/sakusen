package config

import (
	"fmt"
	"reflect"
	"strings"
)

// FrozenEditViolations reports every way updated breaks the rules for editing a
// started task: Steps[0..frozenEnd] of old must be unchanged and in place, every
// workflow-level field must be unchanged, and no later name may be in usedNames.
// Both definitions must already have passed ParseDynamicWorkflow.
func FrozenEditViolations(old, updated *WorkflowConfig, updatedYAML []byte, frozenEnd int, usedNames map[string]bool) []WorkflowError {
	located, syntaxErr := decodeSingleDocument(updatedYAML)
	if syntaxErr != nil {
		return []WorkflowError{*syntaxErr}
	}
	errs := frozenStepViolations(old, updated, frozenEnd)
	errs = append(errs, frozenFieldViolations(old, updated)...)
	errs = append(errs, reusedNameViolations(updated, frozenEnd, usedNames)...)
	return finishErrors(errs, located)
}

func frozenStepViolations(old, updated *WorkflowConfig, frozenEnd int) []WorkflowError {
	var errs []WorkflowError
	for i := 0; i <= frozenEnd && i < len(old.Steps); i++ {
		var found string
		switch {
		case i >= len(updated.Steps):
			found = "it was removed"
		case updated.Steps[i].Name != old.Steps[i].Name:
			found = fmt.Sprintf("found step %q here", updated.Steps[i].Name)
		case !reflect.DeepEqual(old.Steps[i], updated.Steps[i]):
			found = "it was changed"
		default:
			continue
		}
		errs = append(errs, WorkflowError{
			Kind:    issueFrozenStep,
			Path:    fmt.Sprintf("steps[%d]", i),
			Value:   old.Steps[i].Name,
			Message: fmt.Sprintf("step %q at position %d is frozen (started, or inside the current loop) and must stay identical and in this position; %s", old.Steps[i].Name, i+1, found),
		})
	}
	return errs
}

// frozenFieldViolations walks the yaml-tagged fields so a field added later is
// frozen by default.
func frozenFieldViolations(old, updated *WorkflowConfig) []WorkflowError {
	before, after := *old, *updated
	before.Input, after.Input = strings.TrimSpace(old.Input), strings.TrimSpace(updated.Input)
	before.Workdir, after.Workdir = CleanWorkdir(old.Workdir), CleanWorkdir(updated.Workdir)

	var errs []WorkflowError
	oldV, newV := reflect.ValueOf(before), reflect.ValueOf(after)
	typ := oldV.Type()
	for i := range typ.NumField() {
		key, _, _ := strings.Cut(typ.Field(i).Tag.Get("yaml"), ",")
		if key == "" || key == "-" || key == "name" || key == "steps" {
			continue
		}
		if !reflect.DeepEqual(oldV.Field(i).Interface(), newV.Field(i).Interface()) {
			errs = append(errs, WorkflowError{
				Kind:    issueFrozenWorkflowField,
				Path:    key,
				Message: fmt.Sprintf("workflow field %s is frozen once the task has started", key),
			})
		}
	}
	return errs
}

func reusedNameViolations(updated *WorkflowConfig, frozenEnd int, usedNames map[string]bool) []WorkflowError {
	var errs []WorkflowError
	for i := frozenEnd + 1; i < len(updated.Steps); i++ {
		slot := WorkflowConfig{Steps: updated.Steps[i : i+1]}
		for _, name := range slot.AllStepNames() {
			if !usedNames[name] {
				continue
			}
			label := fmt.Sprintf("step %q at position %d", name, i+1)
			if name != updated.Steps[i].Name {
				label = fmt.Sprintf("%q in step %q at position %d", name, updated.Steps[i].Name, i+1)
			}
			errs = append(errs, WorkflowError{
				Kind:    issueStepNameReused,
				Path:    fmt.Sprintf("steps[%d]", i),
				Value:   name,
				Message: label + " reuses the name of a step that already ran in this task",
			})
		}
	}
	return errs
}
