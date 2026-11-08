package db

import (
	"fmt"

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
	if db.dynamicGen == nil {
		db.dynamicGen = make(map[int64]uint64)
	}
	db.dynamicGen[projectID]++
}
