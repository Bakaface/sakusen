//! Held engine text.

use domain::text::quote;

/// A headless agent that wrote its result, then idled out.
pub fn lingering_result_used(step: &str) -> String {
    format!(
        "Step {}: agent wrote its result but kept running, so it was stopped and its result used",
        quote(step)
    )
}
