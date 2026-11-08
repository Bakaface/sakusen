package config

import (
	"strings"
	"testing"
)

func TestDynamicWorkflowReference_ExampleIsValid(t *testing.T) {
	_, example, ok := strings.Cut(DynamicWorkflowReference, "Example:\n")
	if !ok {
		t.Fatal("reference has no example")
	}

	res := ParseDynamicWorkflow([]byte(example), dynamicBase(t))

	if len(res.Errors) != 0 {
		t.Fatalf("example is invalid: %+v", res.Errors)
	}
	var loop, parallel, fanout, human bool
	for _, step := range res.Workflow.Steps {
		loop = loop || step.Loop != nil
		parallel = parallel || step.Parallel != nil
		fanout = fanout || step.Fanout != nil
		human = human || step.Human
	}
	if !loop || !parallel || !fanout || !human {
		t.Errorf("example lacks a feature: loop=%v parallel=%v fanout=%v human=%v", loop, parallel, fanout, human)
	}
}
