//! `list_workflows`.

use config::{Config, StepKind, Workflow};
use domain::instance::Env;
use proto::workflows::{ListWorkflowsResponse, ParallelSummary, StepSummary, WorkflowSummary};
use std::path::PathBuf;
use store::Store;

/// The workflows of the project at `project_path`, registering it when it
/// is new. With none configured the built-in default is listed.
pub(crate) async fn list(store: &Store, env: &Env, project_path: &str) -> Result<ListWorkflowsResponse, String> {
    let path = project_path.trim();
    if path.is_empty() {
        return Err("project_path is required".to_owned());
    }
    let project = store
        .get_or_create_project(PathBuf::from(path))
        .await
        .map_err(|e| format!("failed to resolve project: {e}"))?;
    let (env, dir) = (env.clone(), PathBuf::from(&project.path));
    let cfg = tokio::task::spawn_blocking(move || config::load(&env, &dir))
        .await
        .map_err(|e| format!("failed to load project config: {e}"))?
        .map_err(|e| format!("failed to load project config: {e}"))?;
    let mut workflows: Vec<WorkflowSummary> = cfg.workflows.iter().map(|w| summarize(&cfg, w)).collect();
    if workflows.is_empty() {
        workflows.push(summarize(&cfg, &Workflow::builtin()));
    }
    Ok(ListWorkflowsResponse {
        project_path: project.path,
        project_name: project.name,
        workflows,
    })
}

/// A fanout step with its defaults applied.
fn fanout_summary(f: &config::Fanout) -> proto::workflows::FanoutSummary {
    proto::workflows::FanoutSummary {
        from: f.from.clone(),
        nodes: f
            .nodes
            .iter()
            .map(|n| proto::workflows::FanoutNodeSummary {
                name: n.name.clone(),
                workflow: f.node_workflow(n),
                needs: n.needs.clone(),
                retries: f.node_retries(n),
            })
            .collect(),
        workflow: f.workflow.clone(),
        merge: f.effective_merge().to_owned(),
        require: f.effective_require().to_owned(),
        retries: f.retries,
        allow_empty: f.allow_empty,
    }
}

fn summarize(cfg: &Config, wf: &Workflow) -> WorkflowSummary {
    let steps = wf
        .steps
        .iter()
        .map(|step| {
            let mut entry = StepSummary {
                name: step.name.clone(),
                description: step.description.clone(),
                agent: cfg.step_agent_ref(wf, step),
                tmux: cfg.step_is_tmux(wf, step),
                human: step.human,
                loop_step: step.loop_spec.is_some(),
                advance: if step.advance == "explicit" { step.advance.clone() } else { String::new() },
                parallel: None,
                fanout: None,
            };
            if let Some(p) = &step.parallel {
                // A group runs no agent itself; its branches carry the agents.
                entry.agent.clear();
                entry.tmux = false;
                entry.parallel = Some(ParallelSummary {
                    require: p.effective_require().to_owned(),
                    branches: step
                        .effective_branches()
                        .iter()
                        .map(|b| StepSummary {
                            name: b.name.clone(),
                            description: b.description.clone(),
                            agent: cfg.step_agent_ref(wf, b),
                            ..StepSummary::default()
                        })
                        .collect(),
                });
            }
            if step.kind == StepKind::Fanout {
                entry.agent.clear();
                entry.tmux = false;
                entry.fanout = step.fanout.as_ref().map(fanout_summary);
            }
            entry
        })
        .collect();
    WorkflowSummary {
        name: wf.name.clone(),
        description: wf.description.clone(),
        input: wf.pins.input.clone(),
        worktree: wf.pins.worktree,
        branch: wf.pins.branch.clone(),
        checkout: wf.pins.checkout.clone(),
        target: wf.pins.target.clone(),
        workdir: wf.pins.workdir.clone(),
        fully_spec: wf.is_fully_spec(),
        agent: wf.agent.clone(),
        first_step_is_tmux: wf.steps.first().is_some_and(|s| cfg.step_is_tmux(wf, s)),
        hidden: wf.hidden,
        source: wf.source.clone(),
        steps,
    }
}
