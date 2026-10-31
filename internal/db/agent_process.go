package db

import "time"

// AgentProcess identifies the live agent process group of a running task
// step. StartTime is the OS-reported process start time, used to tell the
// recorded process from a later one that reused its PID.
type AgentProcess struct {
	TaskID     int64
	StepName   string
	PID        int
	PGID       int
	StartTime  string
	RecordedAt time.Time
}

// UpsertAgentProcess records p, replacing any row for the same task step. A
// zero RecordedAt is stamped with the current time.
func (db *DB) UpsertAgentProcess(p AgentProcess) error {
	if p.RecordedAt.IsZero() {
		p.RecordedAt = time.Now()
	}
	_, err := db.sqlDB.Exec(
		`INSERT INTO agent_processes (task_id, step_name, pid, pgid, start_time, recorded_at)
		 VALUES (?, ?, ?, ?, ?, ?)
		 ON CONFLICT(task_id, step_name) DO UPDATE SET
		   pid = excluded.pid, pgid = excluded.pgid,
		   start_time = excluded.start_time, recorded_at = excluded.recorded_at`,
		p.TaskID, p.StepName, p.PID, p.PGID, p.StartTime, p.RecordedAt,
	)
	return err
}

// DeleteAgentProcess removes the row for a task step, if any.
func (db *DB) DeleteAgentProcess(taskID int64, stepName string) error {
	_, err := db.sqlDB.Exec(
		"DELETE FROM agent_processes WHERE task_id = ? AND step_name = ?",
		taskID, stepName,
	)
	return err
}

// ListAgentProcesses returns every recorded agent process, ordered by task
// and step.
func (db *DB) ListAgentProcesses() ([]AgentProcess, error) {
	rows, err := db.sqlDB.Query(
		`SELECT task_id, step_name, pid, pgid, start_time, recorded_at
		 FROM agent_processes ORDER BY task_id, step_name`,
	)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []AgentProcess
	for rows.Next() {
		var p AgentProcess
		if err := rows.Scan(&p.TaskID, &p.StepName, &p.PID, &p.PGID, &p.StartTime, &p.RecordedAt); err != nil {
			return nil, err
		}
		out = append(out, p)
	}
	return out, rows.Err()
}
