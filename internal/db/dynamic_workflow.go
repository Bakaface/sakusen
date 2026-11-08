package db

import (
	"fmt"
	"time"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/task"
)

// DynamicWorkflowRow is one stored dynamic workflow definition.
type DynamicWorkflowRow struct {
	TaskID int64
	YAML   string
}

// CreateDynamicWorkflowTask creates a task named dynamic:<id> together with its
// definition, so a task never exists without one.
func (db *DB) CreateDynamicWorkflowTask(projectID int64, title, input, slug, branchName, branch, targetBranch, checkoutBranch string, status task.Status, priority task.Priority, worktree bool, images []string, trackID *int64, yaml string, origin *task.FanoutOrigin, spawn *task.SpawnOrigin) (*task.Task, error) {
	tx, err := db.sqlDB.Begin()
	if err != nil {
		return nil, err
	}
	defer func() { _ = tx.Rollback() }()

	id, err := insertTask(tx, projectID, title, input, slug, "", branchName, branch, targetBranch, checkoutBranch, status, priority, worktree, images, trackID, origin, spawn)
	if err != nil {
		return nil, err
	}
	if _, err := tx.Exec(`UPDATE tasks SET workflow = ? WHERE id = ?`, config.DynamicWorkflowName(id), id); err != nil {
		return nil, err
	}
	if _, err := tx.Exec(`INSERT INTO dynamic_workflows (task_id, project_id, yaml) VALUES (?, ?, ?)`, id, projectID, yaml); err != nil {
		return nil, fmt.Errorf("failed to store dynamic workflow: %w", err)
	}
	if err := tx.Commit(); err != nil {
		return nil, err
	}

	db.BumpDynamicWorkflowGeneration(projectID)
	return db.GetTask(id)
}

// GetDynamicWorkflow returns the stored definition of taskID, or sql.ErrNoRows
// when it has none.
func (db *DB) GetDynamicWorkflow(taskID int64) (string, error) {
	var yaml string
	err := db.sqlDB.QueryRow(`SELECT yaml FROM dynamic_workflows WHERE task_id = ?`, taskID).Scan(&yaml)
	return yaml, err
}

// ListActiveDynamicWorkflows returns the definitions of the project's
// non-terminal tasks still running them, by task id. A task continued under a
// named workflow keeps its row but is excluded.
func (db *DB) ListActiveDynamicWorkflows(projectID int64) ([]DynamicWorkflowRow, error) {
	rows, err := db.sqlDB.Query(`
		SELECT d.task_id, d.yaml FROM dynamic_workflows d
		JOIN tasks t ON t.id = d.task_id
		WHERE d.project_id = ?
		AND t.status NOT IN (?, ?, ?)
		AND t.workflow = ? || d.task_id
		ORDER BY d.task_id
	`, projectID, task.StatusCompleted, task.StatusFailed, task.StatusMergeFailed, config.DynamicWorkflowPrefix)
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	var out []DynamicWorkflowRow
	for rows.Next() {
		var r DynamicWorkflowRow
		if err := rows.Scan(&r.TaskID, &r.YAML); err != nil {
			return nil, err
		}
		out = append(out, r)
	}
	return out, rows.Err()
}

// DynamicWorkflowGeneration returns the project's in-memory counter of changes
// to its active dynamic workflows.
func (db *DB) DynamicWorkflowGeneration(projectID int64) uint64 {
	db.dynamicGenMu.Lock()
	defer db.dynamicGenMu.Unlock()
	return db.dynamicGen[projectID]
}

// BumpDynamicWorkflowGeneration advances the project's counter.
func (db *DB) BumpDynamicWorkflowGeneration(projectID int64) {
	db.dynamicGenMu.Lock()
	defer db.dynamicGenMu.Unlock()
	db.bumpGenerationLocked(projectID)
}

func (db *DB) bumpGenerationLocked(projectID int64) {
	if db.dynamicGen == nil {
		db.dynamicGen = make(map[int64]uint64)
	}
	db.dynamicGen[projectID]++
}

// ReplacePendingDynamicWorkflow swaps the definition of a task that has not
// started, reporting false when the task no longer qualifies. dynamicGenMu is
// held across the write and the bump so a claim right after the commit cannot
// read the old generation and run a cached definition; no caller may wait on
// that mutex while holding the single DB connection.
func (db *DB) ReplacePendingDynamicWorkflow(taskID, projectID int64, yaml string) (bool, error) {
	db.dynamicGenMu.Lock()
	defer db.dynamicGenMu.Unlock()

	res, err := db.sqlDB.Exec(`
		UPDATE dynamic_workflows SET yaml = ?
		WHERE task_id = ?
		AND EXISTS (SELECT 1 FROM tasks t WHERE t.id = ?
			AND t.status = ? AND t.step_index = 0
			AND t.workflow = ? || ?
			AND NOT EXISTS (SELECT 1 FROM task_steps s WHERE s.task_id = ?))
	`, yaml, taskID, taskID, task.StatusPending, config.DynamicWorkflowPrefix, taskID, taskID)
	if err != nil {
		return false, err
	}
	n, err := res.RowsAffected()
	if err != nil {
		return false, err
	}
	if n == 0 {
		return false, nil
	}
	db.bumpGenerationLocked(projectID)
	return true, nil
}

// ReplaceStartedDynamicWorkflow swaps the definition of a started task, reporting
// false when the task's status or step cursor moved off the given snapshot: the
// frozen boundary the edit was checked against no longer holds. See
// EnterDynamicStep for the other half of that race.
func (db *DB) ReplaceStartedDynamicWorkflow(taskID, projectID int64, stepIndex int, currentStep string, status task.Status, yaml string) (bool, error) {
	db.dynamicGenMu.Lock()
	defer db.dynamicGenMu.Unlock()

	res, err := db.sqlDB.Exec(`
		UPDATE dynamic_workflows SET yaml = ?
		WHERE task_id = ?
		AND EXISTS (SELECT 1 FROM tasks t WHERE t.id = ?
			AND t.status = ? AND t.step_index = ?
			AND COALESCE(t.current_step, '') = ?
			AND t.workflow = ? || ?)
	`, yaml, taskID, taskID, status, stepIndex, currentStep, config.DynamicWorkflowPrefix, taskID)
	if err != nil {
		return false, err
	}
	n, err := res.RowsAffected()
	if err != nil {
		return false, err
	}
	if n == 0 {
		return false, nil
	}
	db.bumpGenerationLocked(projectID)
	return true, nil
}

// EnterDynamicStep moves the step cursor only while the task's definition is
// still expectedYAML, reporting false otherwise. Paired with
// ReplaceStartedDynamicWorkflow: either the edit lands first and the engine
// re-reads the definition, or the cursor moves first and the edit is rejected.
func (db *DB) EnterDynamicStep(taskID int64, stepIndex int, currentStep, expectedYAML string) (bool, error) {
	res, err := db.sqlDB.Exec(`
		UPDATE tasks SET step_index = ?, current_step = ?, updated_at = ?
		WHERE id = ?
		AND EXISTS (SELECT 1 FROM dynamic_workflows WHERE task_id = ? AND yaml = ?)
	`, stepIndex, currentStep, time.Now(), taskID, taskID, expectedYAML)
	if err != nil {
		return false, err
	}
	n, err := res.RowsAffected()
	if err != nil {
		return false, err
	}
	return n > 0, nil
}
