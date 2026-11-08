package config

import (
	"fmt"
	"reflect"
	"slices"
	"strings"

	"gopkg.in/yaml.v3"
)

var (
	workflowConfigType    = reflect.TypeOf(WorkflowConfig{})
	stepConfigType        = reflect.TypeOf(StepConfig{})
	worktreeSyncPathsType = reflect.TypeOf(WorktreeSyncPathsConfig{})
)

// schemaWalker checks a YAML tree against the config structs and removes what
// it rejects, so the remainder decodes. Strictness lives here because the
// custom UnmarshalYAML methods decode through Node.Decode, which drops
// yaml's KnownFields setting.
type schemaWalker struct {
	errs    []WorkflowError
	removed []string
	aliases map[aliasVisit]*aliasOutcome
}

type aliasVisit struct {
	node *yaml.Node
	typ  reflect.Type
}

// aliasOutcome replays a visited alias at its other paths: removed holds
// removals relative to the alias's path.
type aliasOutcome struct {
	ok      bool
	removed []string
}

func newSchemaWalker() *schemaWalker {
	return &schemaWalker{aliases: make(map[aliasVisit]*aliasOutcome)}
}

func (w *schemaWalker) report(kind, path, format string, args ...any) {
	w.errs = append(w.errs, WorkflowError{Kind: kind, Path: path, Message: fmt.Sprintf(format, args...)})
}

// value checks node against t and reports whether it may stay in the tree.
func (w *schemaWalker) value(node *yaml.Node, t reflect.Type, path string) bool {
	if node.Kind == yaml.AliasNode {
		return w.alias(node.Alias, t, path)
	}
	for t.Kind() == reflect.Pointer {
		t = t.Elem()
	}
	if node.Kind == yaml.ScalarNode && node.ShortTag() == "!!null" {
		return true
	}
	switch {
	case t == stepConfigType && node.Kind == yaml.ScalarNode: // a bare step ref
		return true
	case t == worktreeSyncPathsType && node.Kind == yaml.SequenceNode:
		return w.leaf(node, t, path)
	case t.Kind() == reflect.Struct:
		if node.Kind != yaml.MappingNode {
			w.typeError(node, t, path)
			return false
		}
		w.mapping(node, t, path)
		return true
	case t.Kind() == reflect.Slice && t.Elem().Kind() == reflect.Struct:
		if node.Kind != yaml.SequenceNode {
			w.typeError(node, t, path)
			return false
		}
		for i, elem := range node.Content {
			elemPath := fmt.Sprintf("%s[%d]", path, i)
			if !w.value(elem, t.Elem(), elemPath) {
				// An empty entry keeps later indexes matching the document.
				node.Content[i] = &yaml.Node{Kind: yaml.MappingNode, Tag: "!!map"}
				w.removed = append(w.removed, elemPath)
			}
		}
		return true
	}
	return w.leaf(node, t, path)
}

func (w *schemaWalker) alias(target *yaml.Node, t reflect.Type, path string) bool {
	visit := aliasVisit{target, t}
	if seen, ok := w.aliases[visit]; ok {
		for _, rel := range seen.removed {
			w.removed = append(w.removed, path+rel)
		}
		return seen.ok
	}
	outcome := &aliasOutcome{ok: true}
	w.aliases[visit] = outcome
	start := len(w.removed)
	outcome.ok = w.value(target, t, path)
	for _, r := range w.removed[start:] {
		outcome.removed = append(outcome.removed, strings.TrimPrefix(r, path))
	}
	return outcome.ok
}

// leaf uses the real decoder's semantics for anything without nested schema.
func (w *schemaWalker) leaf(node *yaml.Node, t reflect.Type, path string) bool {
	if err := node.Decode(reflect.New(t).Interface()); err != nil {
		w.typeError(node, t, path)
		return false
	}
	return true
}

func (w *schemaWalker) typeError(node *yaml.Node, t reflect.Type, path string) {
	w.report(issueInvalidType, path, "expected %s, got %s", typeDescription(t), nodeDescription(node))
}

func (w *schemaWalker) mapping(node *yaml.Node, t reflect.Type, path string) {
	fields := schemaFields(t)
	seen := make(map[string]bool, len(node.Content)/2)
	kept := node.Content[:0]
	for i := 0; i+1 < len(node.Content); i += 2 {
		key, val := node.Content[i], node.Content[i+1]
		if key.Kind == yaml.ScalarNode && key.Value == "<<" && key.ShortTag() == "!!merge" {
			w.merge(val, t, path)
			kept = append(kept, key, val)
			continue
		}
		if key.Kind != yaml.ScalarNode {
			w.errs = append(w.errs, WorkflowError{Kind: issueUnknownField, Path: path, Line: key.Line, Message: "mapping keys must be plain field names"})
			continue
		}
		keyPath := joinYAMLPath(path, key.Value)
		if seen[key.Value] {
			w.errs = append(w.errs, WorkflowError{Kind: issueSyntax, Path: keyPath, Line: key.Line, Message: fmt.Sprintf("duplicate key %q", key.Value)})
			continue
		}
		seen[key.Value] = true
		if !w.fieldAllowed(key.Value, t, keyPath, fields) || !w.value(val, fields[key.Value], keyPath) {
			w.removed = append(w.removed, keyPath)
			continue
		}
		kept = append(kept, key, val)
	}
	node.Content = kept
}

// merge applies t's schema to the mappings a `<<` key pulls in.
func (w *schemaWalker) merge(node *yaml.Node, t reflect.Type, path string) {
	switch node.Kind {
	case yaml.AliasNode:
		w.alias(node.Alias, t, path)
	case yaml.MappingNode:
		w.mapping(node, t, path)
	case yaml.SequenceNode:
		for _, elem := range node.Content {
			w.merge(elem, t, path)
		}
	default:
		// The decoder rejects any other merge value.
	}
}

func (w *schemaWalker) fieldAllowed(key string, t reflect.Type, path string, fields map[string]reflect.Type) bool {
	if t == workflowConfigType && key == "name" {
		w.errs = append(w.errs, nameForbiddenError())
		return false
	}
	if msg, removed := removedFieldMessage(key, t); removed {
		w.report(issueRemovedField, path, "%s", msg)
		return false
	}
	if _, ok := fields[key]; ok {
		return true
	}
	names := make([]string, 0, len(fields))
	for name := range fields {
		names = append(names, name)
	}
	slices.Sort(names)
	e := WorkflowError{Kind: issueUnknownField, Path: path, Value: key, Valid: names, DidYouMean: closestMatch(key, names)}
	if e.DidYouMean != "" {
		e.Message = fmt.Sprintf("unknown field %q (did you mean %q?); valid fields: %s", key, e.DidYouMean, strings.Join(names, ", "))
	} else {
		e.Message = fmt.Sprintf("unknown field %q; valid fields: %s", key, strings.Join(names, ", "))
	}
	w.errs = append(w.errs, e)
	return false
}

// removedFieldMessage returns the migration text for a key removed from a
// workflow or step.
func removedFieldMessage(key string, t reflect.Type) (string, bool) {
	switch t {
	case workflowConfigType:
		return removedModeFieldMessage(key, "workflow")
	case stepConfigType:
		if key == "allowed_summarization_models" {
			return removedStepSummarizationModelsMessage, true
		}
		return removedModeFieldMessage(key, "step")
	}
	return "", false
}

// schemaFields maps the YAML keys a struct accepts to their field types.
func schemaFields(t reflect.Type) map[string]reflect.Type {
	fields := make(map[string]reflect.Type, t.NumField())
	for i := range t.NumField() {
		f := t.Field(i)
		if !f.IsExported() {
			continue
		}
		name, _, _ := strings.Cut(f.Tag.Get("yaml"), ",")
		if name == "-" {
			continue
		}
		if name == "" {
			name = strings.ToLower(f.Name)
		}
		fields[name] = f.Type
	}
	return fields
}

// maxExpandedYAMLNodes bounds a document with its aliases expanded, far above
// any real workflow.
const maxExpandedYAMLNodes = 100_000

// aliasProblem finds an anchor that contains itself or aliases that expand past
// maxExpandedYAMLNodes. Decoding either would exhaust the stack or memory: each
// Node.Decode in the custom unmarshalers starts a fresh decoder, which loses
// yaml's own cycle and alias-ratio guards.
func aliasProblem(root *yaml.Node) *WorkflowError {
	const inProgress = -1
	sizes := make(map[*yaml.Node]int)
	var problem *WorkflowError
	var size func(n *yaml.Node, path string) int
	size = func(n *yaml.Node, path string) int {
		if problem != nil {
			return 0
		}
		target := n
		if n.Kind == yaml.AliasNode {
			target = n.Alias
		}
		if s, ok := sizes[target]; ok {
			if s == inProgress {
				problem = &WorkflowError{Kind: issueSyntax, Path: path, Line: n.Line, Message: fmt.Sprintf("anchor %q contains itself", target.Anchor)}
				return 0
			}
			return s
		}
		sizes[target] = inProgress
		total := 1
		for i, child := range target.Content {
			childPath := path
			switch {
			case target.Kind == yaml.SequenceNode:
				childPath = fmt.Sprintf("%s[%d]", path, i)
			case target.Kind == yaml.MappingNode && i%2 == 1 && target.Content[i-1].Value != "<<":
				childPath = joinYAMLPath(path, target.Content[i-1].Value)
			}
			total += size(child, childPath)
			if problem == nil && total > maxExpandedYAMLNodes {
				problem = &WorkflowError{Kind: issueSyntax, Path: path, Line: n.Line, Message: fmt.Sprintf("aliases expand to more than %d YAML nodes", maxExpandedYAMLNodes)}
			}
		}
		sizes[target] = total
		return total
	}
	size(root, "")
	return problem
}

func typeDescription(t reflect.Type) string {
	switch t.Kind() {
	case reflect.Int, reflect.Int8, reflect.Int16, reflect.Int32, reflect.Int64:
		return "integer"
	case reflect.Bool:
		return "boolean"
	case reflect.Slice:
		return "a list"
	case reflect.Struct, reflect.Map:
		return "a mapping"
	default:
		return t.Kind().String()
	}
}

func nodeDescription(node *yaml.Node) string {
	switch node.Kind {
	case yaml.MappingNode:
		return "a mapping"
	case yaml.SequenceNode:
		return "a list"
	case yaml.AliasNode:
		return nodeDescription(node.Alias)
	default:
		return fmt.Sprintf("%q", node.Value)
	}
}

func joinYAMLPath(parent, key string) string {
	if parent == "" {
		return key
	}
	return parent + "." + key
}
