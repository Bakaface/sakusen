package config

// DynamicWorkflowReference is the agent-facing format of workflow_yaml.
const DynamicWorkflowReference = `Format of workflow_yaml (the same fields as an entry under workflows: in .sakusen.yml):
- Omit name: the daemon assigns dynamic:<task-id>.
- Every step is written inline, with a unique name and exactly one of prompt, parallel or fanout.
- fanout.workflow must be a named headless workflow from list_workflows with no human step (the name child below is a placeholder).
- Unknown fields are rejected; the error lists valid_values.

Example:
description: Plan, implement, review, spawn follow-ups, approve
on_complete: merge
steps:
  - name: plan
    prompt: "Plan this work: {{task.input}}"
  - name: implement
    prompt: "Implement {{steps.plan.context}}. End with DONE when tests pass."
    loop:
      goto: implement
      max_iterations: 3
      on_max_iterations: fail
      exit_condition:
        step_context_contains: implement
        marker: DONE
  - name: reviews
    parallel:
      require: all
      branches:
        - name: review-code
          prompt: "Review the code. Read only."
        - name: review-tests
          prompt: "Review the tests. Read only."
  - name: split
    prompt: "Call publish_items with one item per follow-up."
  - name: followups
    fanout:
      from: split
      workflow: child
      allow_empty: true
  - name: approve
    human: true
    prompt: "Review the result."
`
