package db

import (
	"database/sql"
	"strings"
	"time"
)

// Chat represents a Claude Code chat session associated with a task step.
type Chat struct {
	ID              int64
	TaskID          int64
	SessionID       string
	TmuxSessionName string
	StepName        string
	CreatedAt       time.Time
	// Kind is ChatKindTmux or ChatKindHeadless.
	Kind string
	// ResumeCount counts headless resumes of SessionID.
	ResumeCount int
	// CompletedAt is set once the headless step finished successfully.
	CompletedAt *time.Time
}

// Chat kinds. Tmux lookups only ever see tmux rows, so a headless session id
// is never handed to a tmux resume.
const (
	ChatKindTmux     = "tmux"
	ChatKindHeadless = "headless"
)

const chatColumns = `id, task_id, session_id, tmux_session_name, step_name, created_at, kind, resume_count, completed_at`

type rowScanner interface {
	Scan(dest ...any) error
}

// scanChat scans one chatColumns row; it returns nil, nil on sql.ErrNoRows.
func scanChat(row rowScanner) (*Chat, error) {
	var c Chat
	var tmuxSessionName, stepName sql.NullString
	var completedAt sql.NullTime
	err := row.Scan(&c.ID, &c.TaskID, &c.SessionID, &tmuxSessionName, &stepName, &c.CreatedAt, &c.Kind, &c.ResumeCount, &completedAt)
	if err != nil {
		if err == sql.ErrNoRows {
			return nil, nil //nolint:nilnil // nil chat means none exists
		}
		return nil, err
	}
	c.TmuxSessionName = tmuxSessionName.String
	c.StepName = stepName.String
	if completedAt.Valid {
		t := completedAt.Time
		c.CompletedAt = &t
	}
	return &c, nil
}

// UpsertChat inserts or updates a chat record for the given task and step.
// If a chat for this task/step combination already exists, it updates the session_id,
// tmux_session_name, and created_at.
func (db *DB) UpsertChat(taskID int64, stepName, sessionID, tmuxSessionName string) error {
	_, err := db.sqlDB.Exec(
		`INSERT INTO chats (task_id, step_name, session_id, tmux_session_name, kind)
		 VALUES (?, ?, ?, ?, ?)
		 ON CONFLICT(task_id, step_name) DO UPDATE SET
		   session_id = excluded.session_id,
		   tmux_session_name = excluded.tmux_session_name,
		   kind = excluded.kind,
		   resume_count = 0,
		   completed_at = NULL,
		   created_at = CURRENT_TIMESTAMP`,
		taskID, stepName, sessionID, tmuxSessionName, ChatKindTmux,
	)
	return err
}

// SetChatSessionID records the authoritative agent session id for a task step,
// preserving any tmux_session_name already stored. Used to record the session
// id carried in a tmux step's turn-end sentinel payload. Unlike UpsertChat it
// does not touch tmux_session_name or created_at, so it never reorders chats
// or wipes the recorded tmux session name.
func (db *DB) SetChatSessionID(taskID int64, stepName, sessionID string) error {
	_, err := db.sqlDB.Exec(
		`INSERT INTO chats (task_id, step_name, session_id, kind)
		 VALUES (?, ?, ?, ?)
		 ON CONFLICT(task_id, step_name) DO UPDATE SET
		   session_id = excluded.session_id,
		   kind = excluded.kind,
		   resume_count = 0,
		   completed_at = NULL`,
		taskID, stepName, sessionID, ChatKindTmux,
	)
	return err
}

// GetLatestChat returns the most recently created tmux chat for a task.
func (db *DB) GetLatestChat(taskID int64) (*Chat, error) {
	return scanChat(db.sqlDB.QueryRow(
		`SELECT `+chatColumns+`
		 FROM chats WHERE task_id = ? AND kind = ? ORDER BY created_at DESC LIMIT 1`,
		taskID, ChatKindTmux,
	))
}

// GetLatestChatForSteps returns the most recently created chat for a task
// among the given step names, or nil when none exists. Used to find the
// resumable conversation of an ad-hoc interactive session, whose chat rows
// are keyed by pseudo-step label ("continue" / "tmux-direct") rather than a
// workflow step name. Unlike GetLatestChat it never returns a row belonging
// to some other step, so a caller can tell "this exact session is resumable"
// from "some conversation exists for this task".
func (db *DB) GetLatestChatForSteps(taskID int64, stepNames []string) (*Chat, error) {
	if len(stepNames) == 0 {
		return nil, nil //nolint:nilnil // nil chat means none exists
	}
	placeholders := make([]string, len(stepNames))
	args := make([]any, 0, len(stepNames)+2)
	args = append(args, taskID, ChatKindTmux)
	for i, name := range stepNames {
		placeholders[i] = "?"
		args = append(args, name)
	}
	query := `SELECT ` + chatColumns + `
		 FROM chats WHERE task_id = ? AND kind = ? AND step_name IN (` + strings.Join(placeholders, ",") + `)
		 ORDER BY created_at DESC, id DESC LIMIT 1`
	return scanChat(db.sqlDB.QueryRow(query, args...))
}

// GetChatByStep returns the tmux chat for a specific task and step.
func (db *DB) GetChatByStep(taskID int64, stepName string) (*Chat, error) {
	return scanChat(db.sqlDB.QueryRow(
		`SELECT `+chatColumns+`
		 FROM chats WHERE task_id = ? AND step_name = ? AND kind = ?`,
		taskID, stepName, ChatKindTmux,
	))
}

// GetChatsByTask returns all chats for a task ordered by creation time ascending.
func (db *DB) GetChatsByTask(taskID int64) ([]*Chat, error) {
	rows, err := db.sqlDB.Query(
		`SELECT `+chatColumns+`
		 FROM chats WHERE task_id = ? ORDER BY created_at ASC`,
		taskID,
	)
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	var chats []*Chat
	for rows.Next() {
		c, err := scanChat(rows)
		if err != nil {
			return nil, err
		}
		chats = append(chats, c)
	}
	return chats, rows.Err()
}

// DeleteChatsForTask deletes all chat records for a task.
func (db *DB) DeleteChatsForTask(taskID int64) error {
	_, err := db.sqlDB.Exec(`DELETE FROM chats WHERE task_id = ?`, taskID)
	return err
}

// DeleteChatsForSteps deletes chat records for a task scoped to the given
// step names. Used by partial retry: chats for steps before the retry point
// are preserved so {{step_chats.X.session_id}}-style references (if any) and
// /continue resumes for earlier steps still resolve.
func (db *DB) DeleteChatsForSteps(taskID int64, stepNames []string) error {
	if len(stepNames) == 0 {
		return nil
	}
	placeholders := make([]string, len(stepNames))
	args := make([]any, 0, len(stepNames)+1)
	args = append(args, taskID)
	for i, name := range stepNames {
		placeholders[i] = "?"
		args = append(args, name)
	}
	query := `DELETE FROM chats WHERE task_id = ? AND step_name IN (` + strings.Join(placeholders, ",") + `)`
	_, err := db.sqlDB.Exec(query, args...)
	return err
}

// markHeadlessRestarts leaves a headless_restarts tombstone for every headless
// chat of the task among stepNames (all steps when stepNames is nil), so the
// step's next fresh run can report an explicit restart once the chat row is
// deleted.
func (db *DB) markHeadlessRestarts(taskID int64, stepNames []string) error {
	query := `INSERT OR IGNORE INTO headless_restarts (task_id, step_name)
		 SELECT task_id, step_name FROM chats
		 WHERE task_id = ? AND kind = ? AND step_name IS NOT NULL`
	args := []any{taskID, ChatKindHeadless}
	if stepNames != nil {
		if len(stepNames) == 0 {
			return nil
		}
		placeholders := make([]string, len(stepNames))
		for i, name := range stepNames {
			placeholders[i] = "?"
			args = append(args, name)
		}
		query += ` AND step_name IN (` + strings.Join(placeholders, ",") + `)`
	}
	_, err := db.sqlDB.Exec(query, args...)
	return err
}

// ConsumeHeadlessRestart deletes the restart tombstone of a task step and
// reports whether one existed.
func (db *DB) ConsumeHeadlessRestart(taskID int64, stepName string) (bool, error) {
	res, err := db.sqlDB.Exec(
		`DELETE FROM headless_restarts WHERE task_id = ? AND step_name = ?`,
		taskID, stepName,
	)
	if err != nil {
		return false, err
	}
	n, err := res.RowsAffected()
	return n > 0, err
}

// RecordHeadlessSession records the session id of a headless step's fresh
// launch, overwriting any existing row for the step and resetting its resume
// count and completion. It also clears the step's restart tombstone.
func (db *DB) RecordHeadlessSession(taskID int64, stepName, sessionID string) error {
	if _, err := db.ConsumeHeadlessRestart(taskID, stepName); err != nil {
		return err
	}
	_, err := db.sqlDB.Exec(
		`INSERT INTO chats (task_id, step_name, session_id, kind)
		 VALUES (?, ?, ?, ?)
		 ON CONFLICT(task_id, step_name) DO UPDATE SET
		   session_id = excluded.session_id,
		   tmux_session_name = NULL,
		   kind = excluded.kind,
		   resume_count = 0,
		   completed_at = NULL,
		   created_at = CURRENT_TIMESTAMP`,
		taskID, stepName, sessionID, ChatKindHeadless,
	)
	return err
}

// GetHeadlessChat returns the headless chat for a task step, or nil when none
// exists.
func (db *DB) GetHeadlessChat(taskID int64, stepName string) (*Chat, error) {
	return scanChat(db.sqlDB.QueryRow(
		`SELECT `+chatColumns+`
		 FROM chats WHERE task_id = ? AND step_name = ? AND kind = ?`,
		taskID, stepName, ChatKindHeadless,
	))
}

// IncrementChatResumeCount bumps the resume count of a task step's headless
// chat.
func (db *DB) IncrementChatResumeCount(taskID int64, stepName string) error {
	_, err := db.sqlDB.Exec(
		`UPDATE chats SET resume_count = resume_count + 1
		 WHERE task_id = ? AND step_name = ? AND kind = ?`,
		taskID, stepName, ChatKindHeadless,
	)
	return err
}

// MarkChatCompleted stamps a task step's headless chat as completed.
func (db *DB) MarkChatCompleted(taskID int64, stepName string) error {
	_, err := db.sqlDB.Exec(
		`UPDATE chats SET completed_at = CURRENT_TIMESTAMP
		 WHERE task_id = ? AND step_name = ? AND kind = ?`,
		taskID, stepName, ChatKindHeadless,
	)
	return err
}
