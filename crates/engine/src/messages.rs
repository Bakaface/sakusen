//! Held engine text.

use domain::text::quote;

/// A headless agent that wrote its result, then idled out.
pub fn lingering_result_used(step: &str) -> String {
    format!(
        "Step {}: agent wrote its result but kept running, so it was stopped and its result used",
        quote(step)
    )
}

/// The error of a step whose agent called `fail_step`.
pub fn step_reported_failure(step: &str, reason: &str) -> String {
    format!("step {} reported failure: {reason}", quote(step))
}

/// The task log line of a step whose agent called `fail_step`.
pub fn step_reported_failure_log(step: &str, reason: &str) -> String {
    format!("Step {} reported failure: {reason}", quote(step))
}

/// The failure reason of a parallel branch whose agent called `fail_step`.
pub fn branch_reported_failure(reason: &str) -> String {
    format!("reported failure: {reason}")
}

/// A follow-up whose origin's branch is on `origin` but whose target could not be established.
pub fn follow_up_target_unresolved(task: i64, origin: i64, branch: &str, base: &str, cause: &str) -> String {
    format!(
        "task #{task} follows up task #{origin}, whose branch {branch} is on origin, but its target could not be \
         established ({cause}); not falling back to {base}. Create the follow-up with target_branch {branch} \
         (CLI --target {branch}) to land on the PR branch, or with target_branch {base} to land on the base branch"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follow_up_refusal_names_both_tasks_the_cause_and_the_fix() {
        let m = follow_up_target_unresolved(2, 1, "sakusen/1-pr", "main", "origin unreachable");
        for want in ["task #2", "task #1", "sakusen/1-pr", "(origin unreachable)", "target_branch sakusen/1-pr", "--target sakusen/1-pr", "target_branch main"] {
            assert!(m.contains(want), "{want:?} missing from {m:?}");
        }
    }
}
