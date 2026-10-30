package db

import (
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/task"
)

func mustRecordHeadless(t *testing.T, database *DB, taskID int64, step, sessionID string) {
	t.Helper()
	if err := database.RecordHeadlessSession(taskID, step, sessionID); err != nil {
		t.Fatalf("RecordHeadlessSession(%s): %v", step, err)
	}
}

func mustHeadlessChat(t *testing.T, database *DB, taskID int64, step string) *Chat {
	t.Helper()
	c, err := database.GetHeadlessChat(taskID, step)
	if err != nil {
		t.Fatalf("GetHeadlessChat(%s): %v", step, err)
	}
	return c
}

func setTaskRunning(t *testing.T, database *DB, id int64) {
	t.Helper()
	if _, err := database.sqlDB.Exec(`UPDATE tasks SET status = ? WHERE id = ?`, task.StatusRunning, id); err != nil {
		t.Fatal(err)
	}
}

// TestMigrateV30ChatColumns rolls a database back to version 29 by dropping
// the headless chat columns, then checks migrate() restores them and that a
// pre-existing row reads as an unresumed tmux chat.
func TestMigrateV30ChatColumns(t *testing.T) {
	database, projID := newDepTestDB(t)
	tk := mustCreateTask(t, database, projID, "legacy", task.StatusRunning)

	for _, stmt := range []string{
		`ALTER TABLE chats DROP COLUMN kind`,
		`ALTER TABLE chats DROP COLUMN resume_count`,
		`ALTER TABLE chats DROP COLUMN completed_at`,
		`UPDATE schema_version SET version = 29`,
	} {
		if _, err := database.sqlDB.Exec(stmt); err != nil {
			t.Fatalf("%s: %v", stmt, err)
		}
	}
	if _, err := database.sqlDB.Exec(`INSERT INTO chats (task_id, step_name, session_id, tmux_session_name) VALUES (?, 'impl', 's1', 'tmux-1')`, tk.ID); err != nil {
		t.Fatalf("seed chat: %v", err)
	}

	if err := database.migrate(); err != nil {
		t.Fatalf("migrate: %v", err)
	}
	for _, col := range []string{"kind", "resume_count", "completed_at"} {
		has, err := database.tableHasColumn("chats", col)
		if err != nil || !has {
			t.Errorf("chats.%s missing after migrate (err=%v)", col, err)
		}
	}
	c, err := database.GetChatByStep(tk.ID, "impl")
	if err != nil || c == nil {
		t.Fatalf("GetChatByStep = %v, %v", c, err)
	}
	if c.Kind != ChatKindTmux || c.ResumeCount != 0 || c.CompletedAt != nil {
		t.Errorf("migrated row = kind %q count %d completed %v, want tmux/0/nil", c.Kind, c.ResumeCount, c.CompletedAt)
	}

	var version int
	if err := database.sqlDB.QueryRow(`SELECT COALESCE(MAX(version), 0) FROM schema_version`).Scan(&version); err != nil {
		t.Fatal(err)
	}
	if version != latestSchemaVersion {
		t.Errorf("schema_version = %d, want %d", version, latestSchemaVersion)
	}
}

func TestHeadlessChatRoundTrip(t *testing.T) {
	database, projID := newDepTestDB(t)
	tk := mustCreateTask(t, database, projID, "t", task.StatusRunning)

	if c := mustHeadlessChat(t, database, tk.ID, "impl"); c != nil {
		t.Fatalf("GetHeadlessChat before record = %+v, want nil", c)
	}

	mustRecordHeadless(t, database, tk.ID, "impl", "sess-1")
	c := mustHeadlessChat(t, database, tk.ID, "impl")
	if c == nil {
		t.Fatal("GetHeadlessChat = nil after record")
	}
	if c.SessionID != "sess-1" || c.Kind != ChatKindHeadless || c.ResumeCount != 0 || c.CompletedAt != nil {
		t.Errorf("recorded = %+v, want sess-1/headless/0/not completed", c)
	}

	for range 2 {
		if err := database.IncrementChatResumeCount(tk.ID, "impl"); err != nil {
			t.Fatal(err)
		}
	}
	if c := mustHeadlessChat(t, database, tk.ID, "impl"); c.ResumeCount != 2 {
		t.Errorf("ResumeCount = %d, want 2", c.ResumeCount)
	}

	if err := database.MarkChatCompleted(tk.ID, "impl"); err != nil {
		t.Fatal(err)
	}
	if c := mustHeadlessChat(t, database, tk.ID, "impl"); c.CompletedAt == nil {
		t.Error("CompletedAt = nil after MarkChatCompleted")
	}

	mustRecordHeadless(t, database, tk.ID, "impl", "sess-2")
	c = mustHeadlessChat(t, database, tk.ID, "impl")
	if c.SessionID != "sess-2" || c.ResumeCount != 0 || c.CompletedAt != nil {
		t.Errorf("re-recorded = %+v, want sess-2/0/not completed", c)
	}
}

func TestHeadlessChatIgnoresTmuxRow(t *testing.T) {
	database, projID := newDepTestDB(t)
	tk := mustCreateTask(t, database, projID, "t", task.StatusTmux)

	if err := database.UpsertChat(tk.ID, "impl", "tmux-sess", "tmux-1"); err != nil {
		t.Fatal(err)
	}
	if c := mustHeadlessChat(t, database, tk.ID, "impl"); c != nil {
		t.Errorf("GetHeadlessChat on tmux row = %+v, want nil", c)
	}
	// Writers scoped to headless rows leave the tmux row alone.
	if err := database.IncrementChatResumeCount(tk.ID, "impl"); err != nil {
		t.Fatal(err)
	}
	if err := database.MarkChatCompleted(tk.ID, "impl"); err != nil {
		t.Fatal(err)
	}
	c, err := database.GetChatByStep(tk.ID, "impl")
	if err != nil || c == nil {
		t.Fatalf("GetChatByStep = %v, %v", c, err)
	}
	if c.ResumeCount != 0 || c.CompletedAt != nil {
		t.Errorf("tmux row = count %d completed %v, want untouched", c.ResumeCount, c.CompletedAt)
	}
}

func TestTmuxChatLookupsSkipHeadlessRows(t *testing.T) {
	database, projID := newDepTestDB(t)
	tk := mustCreateTask(t, database, projID, "t", task.StatusRunning)

	mustRecordHeadless(t, database, tk.ID, "b", "headless-b")
	if c, err := database.GetLatestChat(tk.ID); err != nil || c != nil {
		t.Errorf("GetLatestChat with only headless rows = %+v, %v; want nil", c, err)
	}
	if c, err := database.GetLatestChatForSteps(tk.ID, []string{"b"}); err != nil || c != nil {
		t.Errorf("GetLatestChatForSteps on headless step = %+v, %v; want nil", c, err)
	}
	if c, err := database.GetChatByStep(tk.ID, "b"); err != nil || c != nil {
		t.Errorf("GetChatByStep on headless step = %+v, %v; want nil", c, err)
	}

	if err := database.UpsertChat(tk.ID, "a", "tmux-a", "tmux-1"); err != nil {
		t.Fatal(err)
	}
	// Make the headless row strictly newer than the tmux one.
	if _, err := database.sqlDB.Exec(`UPDATE chats SET created_at = ? WHERE task_id = ? AND step_name = 'a'`, time.Now().Add(-time.Hour), tk.ID); err != nil {
		t.Fatal(err)
	}
	c, err := database.GetLatestChat(tk.ID)
	if err != nil || c == nil {
		t.Fatalf("GetLatestChat = %v, %v", c, err)
	}
	if c.StepName != "a" || c.Kind != ChatKindTmux {
		t.Errorf("GetLatestChat = step %q kind %q, want tmux row a", c.StepName, c.Kind)
	}

	all, err := database.GetChatsByTask(tk.ID)
	if err != nil {
		t.Fatal(err)
	}
	if len(all) != 2 {
		t.Errorf("GetChatsByTask returned %d chats, want 2", len(all))
	}
}

func TestTmuxChatWritersSetTmuxKind(t *testing.T) {
	database, projID := newDepTestDB(t)
	tk := mustCreateTask(t, database, projID, "t", task.StatusTmux)

	mustRecordHeadless(t, database, tk.ID, "a", "h-a")
	mustRecordHeadless(t, database, tk.ID, "b", "h-b")
	if err := database.UpsertChat(tk.ID, "a", "tmux-a", "tmux-1"); err != nil {
		t.Fatal(err)
	}
	if err := database.SetChatSessionID(tk.ID, "b", "tmux-b"); err != nil {
		t.Fatal(err)
	}
	if err := database.SetChatSessionID(tk.ID, "c", "tmux-c"); err != nil {
		t.Fatal(err)
	}
	for step, want := range map[string]string{"a": "tmux-a", "b": "tmux-b", "c": "tmux-c"} {
		c, err := database.GetChatByStep(tk.ID, step)
		if err != nil || c == nil {
			t.Fatalf("GetChatByStep(%s) = %v, %v", step, c, err)
		}
		if c.Kind != ChatKindTmux || c.SessionID != want {
			t.Errorf("step %s = kind %q session %q, want tmux/%s", step, c.Kind, c.SessionID, want)
		}
	}
}

// An interrupted run and an automatic step retry must keep the step's
// headless session so it can be resumed.
func TestHeadlessChatSurvivesResumeAndScheduledRetry(t *testing.T) {
	database, projID := newDepTestDB(t)
	tk := mustCreateTask(t, database, projID, "t", task.StatusRunning)

	mustRecordHeadless(t, database, tk.ID, "impl", "sess-1")
	if err := database.IncrementChatResumeCount(tk.ID, "impl"); err != nil {
		t.Fatal(err)
	}
	check := func(after string) {
		t.Helper()
		c := mustHeadlessChat(t, database, tk.ID, "impl")
		if c == nil {
			t.Fatalf("headless chat gone after %s", after)
		}
		if c.SessionID != "sess-1" || c.ResumeCount != 1 || c.CompletedAt != nil {
			t.Errorf("after %s: %+v, want sess-1/1/not completed", after, c)
		}
	}

	if ok, err := database.ResetTaskForResume(tk.ID); err != nil || !ok {
		t.Fatalf("ResetTaskForResume = %v, %v", ok, err)
	}
	check("ResetTaskForResume")

	setTaskRunning(t, database, tk.ID)
	if ok, err := database.ScheduleStepRetry(tk.ID, time.Now().Add(time.Minute), "transient", true, "boom"); err != nil || !ok {
		t.Fatalf("ScheduleStepRetry = %v, %v", ok, err)
	}
	check("ScheduleStepRetry")
}

func TestRetryResetsDeleteHeadlessChats(t *testing.T) {
	steps := []string{"a", "b", "c"}
	for _, tc := range []struct {
		name  string
		reset func(*DB, int64) error
		gone  []string
		kept  []string
	}{
		{"ResetTaskForRetry", func(d *DB, id int64) error { return d.ResetTaskForRetry(id) }, steps, nil},
		{"ResetTaskForRetryAtStep", func(d *DB, id int64) error { return d.ResetTaskForRetryAtStep(id, 1, []string{"b", "c"}) }, []string{"b", "c"}, []string{"a"}},
		{"ResetTaskForContinue", func(d *DB, id int64) error { return d.ResetTaskForContinue(id, "wf", "more") }, steps, nil},
		{"ResetTaskForRetryFromStep", func(d *DB, id int64) error { return d.ResetTaskForRetryFromStep(id) }, steps, nil},
	} {
		t.Run(tc.name, func(t *testing.T) {
			database, projID := newDepTestDB(t)
			tk := mustCreateTask(t, database, projID, "t", task.StatusFailed)
			for _, s := range steps {
				mustRecordHeadless(t, database, tk.ID, s, "sess-"+s)
			}
			if err := tc.reset(database, tk.ID); err != nil {
				t.Fatalf("reset: %v", err)
			}
			for _, s := range tc.gone {
				if c := mustHeadlessChat(t, database, tk.ID, s); c != nil {
					t.Errorf("chat %s survived reset", s)
				}
			}
			for _, s := range tc.kept {
				if c := mustHeadlessChat(t, database, tk.ID, s); c == nil {
					t.Errorf("chat %s deleted by reset", s)
				}
			}
		})
	}
}

func TestResetTaskForRetryAtStepResumeKeepsRetriedChat(t *testing.T) {
	database, projID := newDepTestDB(t)
	tk := mustCreateTask(t, database, projID, "t", task.StatusFailed)
	for _, s := range []string{"a", "b", "c"} {
		if err := database.CreateTaskStep(tk.ID, s); err != nil {
			t.Fatal(err)
		}
		mustRecordHeadless(t, database, tk.ID, s, "sess-"+s)
	}
	if err := database.IncrementChatResumeCount(tk.ID, "b"); err != nil {
		t.Fatal(err)
	}

	if err := database.ResetTaskForRetryAtStepResume(tk.ID, 1, []string{"b", "c"}); err != nil {
		t.Fatalf("ResetTaskForRetryAtStepResume: %v", err)
	}

	got, err := database.GetTask(tk.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.Status != task.StatusPending || got.StepIndex != 1 {
		t.Errorf("task = %s at step %d, want pending at 1", got.Status, got.StepIndex)
	}

	if c := mustHeadlessChat(t, database, tk.ID, "b"); c == nil || c.SessionID != "sess-b" || c.ResumeCount != 1 || c.CompletedAt != nil {
		t.Errorf("chat b = %+v, want unchanged sess-b/1/not completed", c)
	}
	if c := mustHeadlessChat(t, database, tk.ID, "c"); c != nil {
		t.Errorf("chat c survived: %+v", c)
	}
	if c := mustHeadlessChat(t, database, tk.ID, "a"); c == nil {
		t.Error("chat a deleted")
	}

	rows, err := database.GetTaskStepRows(tk.ID)
	if err != nil {
		t.Fatal(err)
	}
	if _, ok := rows["a"]; !ok {
		t.Error("task_steps row a deleted")
	}
	for _, s := range []string{"b", "c"} {
		if _, ok := rows[s]; ok {
			t.Errorf("task_steps row %s survived", s)
		}
	}
}

// TestTmuxWriteClearsHeadlessState checks that a tmux write taking over a
// headless row leaves no resume count or completion behind.
func TestTmuxWriteClearsHeadlessState(t *testing.T) {
	for name, write := range map[string]func(*DB, int64) error{
		"SetChatSessionID": func(d *DB, id int64) error { return d.SetChatSessionID(id, "impl", "tmux-sess") },
		"UpsertChat":       func(d *DB, id int64) error { return d.UpsertChat(id, "impl", "tmux-sess", "tmux-1") },
	} {
		t.Run(name, func(t *testing.T) {
			database, projID := newDepTestDB(t)
			tk := mustCreateTask(t, database, projID, "convert", task.StatusRunning)
			mustRecordHeadless(t, database, tk.ID, "impl", "11111111-1111-1111-1111-111111111111")
			if err := database.IncrementChatResumeCount(tk.ID, "impl"); err != nil {
				t.Fatal(err)
			}
			if err := database.MarkChatCompleted(tk.ID, "impl"); err != nil {
				t.Fatal(err)
			}

			if err := write(database, tk.ID); err != nil {
				t.Fatalf("%s: %v", name, err)
			}
			c, err := database.GetChatByStep(tk.ID, "impl")
			if err != nil || c == nil {
				t.Fatalf("GetChatByStep = %v, %v", c, err)
			}
			if c.Kind != ChatKindTmux || c.ResumeCount != 0 || c.CompletedAt != nil {
				t.Errorf("row = kind %q count %d completed %v, want tmux/0/nil", c.Kind, c.ResumeCount, c.CompletedAt)
			}
		})
	}
}

func headlessRestarts(t *testing.T, database *DB, taskID int64) map[string]bool {
	t.Helper()
	rows, err := database.sqlDB.Query(`SELECT step_name FROM headless_restarts WHERE task_id = ?`, taskID)
	if err != nil {
		t.Fatal(err)
	}
	defer rows.Close()
	got := map[string]bool{}
	for rows.Next() {
		var s string
		if err := rows.Scan(&s); err != nil {
			t.Fatal(err)
		}
		got[s] = true
	}
	if err := rows.Err(); err != nil {
		t.Fatal(err)
	}
	return got
}

func TestExplicitResetsTombstoneHeadlessChats(t *testing.T) {
	for _, tc := range []struct {
		name  string
		reset func(*DB, int64) error
		want  []string
	}{
		{"ResetTaskForRetry", func(d *DB, id int64) error { return d.ResetTaskForRetry(id) }, []string{"a", "b", "c"}},
		{"ResetTaskForRetryFromStep", func(d *DB, id int64) error { return d.ResetTaskForRetryFromStep(id) }, []string{"a", "b", "c"}},
		{"ResetTaskForRetryAtStep", func(d *DB, id int64) error {
			return d.ResetTaskForRetryAtStep(id, 1, []string{"b", "c", "tmux"})
		}, []string{"b", "c"}},
		{"ResetTaskForRetryAtStepResume", func(d *DB, id int64) error {
			return d.ResetTaskForRetryAtStepResume(id, 1, []string{"b", "c", "tmux"})
		}, []string{"c"}},
		{"ResetTaskForContinue prompt", func(d *DB, id int64) error { return d.ResetTaskForContinue(id, "wf", "more") }, []string{"a", "b", "c"}},
		{"ResetTaskForContinue", func(d *DB, id int64) error { return d.ResetTaskForContinue(id, "wf", "") }, []string{"a", "b", "c"}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			database, projID := newDepTestDB(t)
			tk := mustCreateTask(t, database, projID, "t", task.StatusFailed)
			for _, s := range []string{"a", "b", "c"} {
				mustRecordHeadless(t, database, tk.ID, s, "sess-"+s)
			}
			if err := database.UpsertChat(tk.ID, "tmux", "sess-tmux", "tmux-1"); err != nil {
				t.Fatal(err)
			}
			if err := tc.reset(database, tk.ID); err != nil {
				t.Fatalf("reset: %v", err)
			}
			got := headlessRestarts(t, database, tk.ID)
			if len(got) != len(tc.want) {
				t.Errorf("tombstones = %v, want %v", got, tc.want)
			}
			for _, s := range tc.want {
				if !got[s] {
					t.Errorf("tombstones = %v, missing %s", got, s)
				}
			}
		})
	}
}

func TestKeepPathsLeaveNoTombstone(t *testing.T) {
	database, projID := newDepTestDB(t)
	tk := mustCreateTask(t, database, projID, "t", task.StatusRunning)
	mustRecordHeadless(t, database, tk.ID, "impl", "sess")
	if _, err := database.ResetTaskForResume(tk.ID); err != nil {
		t.Fatal(err)
	}
	setTaskRunning(t, database, tk.ID)
	if _, err := database.ScheduleStepRetry(tk.ID, time.Now(), "transient", true, "boom"); err != nil {
		t.Fatal(err)
	}
	if got := headlessRestarts(t, database, tk.ID); len(got) != 0 {
		t.Errorf("tombstones = %v, want none", got)
	}
}

func TestConsumeHeadlessRestart(t *testing.T) {
	database, projID := newDepTestDB(t)
	tk := mustCreateTask(t, database, projID, "t", task.StatusFailed)
	mustRecordHeadless(t, database, tk.ID, "impl", "sess")
	if err := database.ResetTaskForRetry(tk.ID); err != nil {
		t.Fatal(err)
	}
	for i, want := range []bool{true, false} {
		got, err := database.ConsumeHeadlessRestart(tk.ID, "impl")
		if err != nil {
			t.Fatal(err)
		}
		if got != want {
			t.Errorf("consume #%d = %v, want %v", i+1, got, want)
		}
	}
}

func TestRecordHeadlessSessionClearsTombstone(t *testing.T) {
	database, projID := newDepTestDB(t)
	tk := mustCreateTask(t, database, projID, "t", task.StatusFailed)
	mustRecordHeadless(t, database, tk.ID, "impl", "sess")
	if err := database.ResetTaskForRetry(tk.ID); err != nil {
		t.Fatal(err)
	}
	mustRecordHeadless(t, database, tk.ID, "impl", "sess-2")
	if got := headlessRestarts(t, database, tk.ID); len(got) != 0 {
		t.Errorf("tombstones = %v, want none after a new record", got)
	}
}

func TestDeleteTaskRemovesTombstones(t *testing.T) {
	database, projID := newDepTestDB(t)
	tk := mustCreateTask(t, database, projID, "t", task.StatusFailed)
	mustRecordHeadless(t, database, tk.ID, "impl", "sess")
	if err := database.ResetTaskForRetry(tk.ID); err != nil {
		t.Fatal(err)
	}
	if err := database.DeleteTask(tk.ID); err != nil {
		t.Fatal(err)
	}
	if got := headlessRestarts(t, database, tk.ID); len(got) != 0 {
		t.Errorf("tombstones = %v, want none after delete", got)
	}
}

// TestMigrateV31HeadlessRestarts rolls a database back to version 30 by
// dropping headless_restarts, then checks migrate() recreates it.
func TestMigrateV31HeadlessRestarts(t *testing.T) {
	database, _ := newDepTestDB(t)
	for _, stmt := range []string{
		`DROP TABLE headless_restarts`,
		`UPDATE schema_version SET version = 30`,
	} {
		if _, err := database.sqlDB.Exec(stmt); err != nil {
			t.Fatalf("%s: %v", stmt, err)
		}
	}
	if err := database.migrate(); err != nil {
		t.Fatalf("migrate: %v", err)
	}
	if _, err := database.ConsumeHeadlessRestart(1, "impl"); err != nil {
		t.Errorf("headless_restarts missing after migrate: %v", err)
	}
	var version int
	if err := database.sqlDB.QueryRow(`SELECT COALESCE(MAX(version), 0) FROM schema_version`).Scan(&version); err != nil {
		t.Fatal(err)
	}
	if version != latestSchemaVersion {
		t.Errorf("schema_version = %d, want %d", version, latestSchemaVersion)
	}
}
