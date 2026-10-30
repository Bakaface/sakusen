package db

import (
	"database/sql"
	"fmt"
	"regexp"
	"strings"
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/task"
)

var canonicalTimeRe = regexp.MustCompile(`^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}(\.\d+)?\+00:00$`)

func rawTime(t *testing.T, database *DB, table, column string, rowid int64) sql.NullString {
	t.Helper()
	var raw sql.NullString
	q := fmt.Sprintf(`SELECT CAST(%s AS TEXT) FROM %s WHERE rowid = ?`, column, table)
	if err := database.sqlDB.QueryRow(q, rowid).Scan(&raw); err != nil {
		t.Fatalf("read raw %s.%s: %v", table, column, err)
	}
	return raw
}

func julianDayNotNull(t *testing.T, database *DB, table, column string, rowid int64) bool {
	t.Helper()
	var jd sql.NullFloat64
	q := fmt.Sprintf(`SELECT julianday(%s) FROM %s WHERE rowid = ?`, column, table)
	if err := database.sqlDB.QueryRow(q, rowid).Scan(&jd); err != nil {
		t.Fatalf("julianday %s.%s: %v", table, column, err)
	}
	return jd.Valid
}

func newTimestampTask(t *testing.T, database *DB) (*Project, *task.Task) {
	t.Helper()
	proj, err := database.GetOrCreateProject(t.TempDir())
	if err != nil {
		t.Fatalf("GetOrCreateProject: %v", err)
	}
	tk, err := database.CreateTask(proj.ID, "Task", "input", "slug", "default", "", task.StatusPending, nil)
	if err != nil {
		t.Fatalf("CreateTask: %v", err)
	}
	return proj, tk
}

func TestTimestampsStoredAsUTC(t *testing.T) {
	database := openTestDB(t)
	_, tk := newTimestampTask(t, database)

	if ok, err := database.ClaimTask(tk.ID); err != nil || !ok {
		t.Fatalf("ClaimTask = %v, %v", ok, err)
	}
	if err := database.CreateTaskStep(tk.ID, "plan"); err != nil {
		t.Fatalf("CreateTaskStep: %v", err)
	}
	if err := database.CompleteTaskStep(tk.ID, "plan", nil, 0); err != nil {
		t.Fatalf("CompleteTaskStep: %v", err)
	}

	raw := rawTime(t, database, "tasks", "started_at", tk.ID)
	if !canonicalTimeRe.MatchString(raw.String) {
		t.Errorf("tasks.started_at stored as %q, want UTC canonical form", raw.String)
	}
	if !julianDayNotNull(t, database, "tasks", "started_at", tk.ID) {
		t.Error("julianday(tasks.started_at) is NULL")
	}
	var stepRaw string
	if err := database.sqlDB.QueryRow(`SELECT CAST(completed_at AS TEXT) FROM task_steps WHERE task_id = ?`, tk.ID).Scan(&stepRaw); err != nil {
		t.Fatalf("read task_steps.completed_at: %v", err)
	}
	if !canonicalTimeRe.MatchString(stepRaw) {
		t.Errorf("task_steps.completed_at stored as %q, want UTC canonical form", stepRaw)
	}

	got, err := database.GetTask(tk.ID)
	if err != nil {
		t.Fatalf("GetTask: %v", err)
	}
	if got.StartedAt == nil || time.Since(*got.StartedAt).Abs() > 10*time.Second {
		t.Errorf("StartedAt = %v, want close to now", got.StartedAt)
	}

	at := time.Date(2026, 5, 24, 6, 23, 30, 304661000, time.FixedZone("+04", 4*3600))
	if err := database.SetTaskHibernatedAt(tk.ID, &at); err != nil {
		t.Fatalf("SetTaskHibernatedAt: %v", err)
	}
	if raw := rawTime(t, database, "tasks", "hibernated_at", tk.ID); raw.String != "2026-05-24 02:23:30.304661+00:00" {
		t.Errorf("hibernated_at stored as %q, want UTC wall clock", raw.String)
	}
	got, err = database.GetTask(tk.ID)
	if err != nil {
		t.Fatalf("GetTask: %v", err)
	}
	if got.HibernatedAt == nil || !got.HibernatedAt.Equal(at) {
		t.Errorf("HibernatedAt = %v, want %v", got.HibernatedAt, at)
	}
}

func TestLegacyTimestampsStillScan(t *testing.T) {
	database := openTestDB(t)
	proj, tk := newTimestampTask(t, database)
	if err := database.CreateTaskStep(tk.ID, "plan"); err != nil {
		t.Fatalf("CreateTaskStep: %v", err)
	}
	tr, err := database.CreateTrack(&proj.ID, "Track", "track", "", "", "", nil)
	if err != nil {
		t.Fatalf("CreateTrack: %v", err)
	}
	def, err := database.UpsertPeriodicDef(proj.ID, "nightly", "@daily", "", "default", "", "", false, time.Now())
	if err != nil {
		t.Fatalf("UpsertPeriodicDef: %v", err)
	}

	const legacy = "2026-05-24 06:23:30.304661 +0400 +04 m=+9945.815799418"
	want := time.Date(2026, 5, 24, 2, 23, 30, 304661000, time.UTC)
	for _, stmt := range []struct {
		q    string
		args []any
	}{
		{`UPDATE tasks SET started_at = ? WHERE id = ?`, []any{legacy, tk.ID}},
		{`UPDATE task_steps SET completed_at = ? WHERE task_id = ?`, []any{legacy, tk.ID}},
		{`UPDATE tracks SET updated_at = ? WHERE id = ?`, []any{"2026-05-24 11:23:30.304661 +0900 JST m=+12.5", tr.ID}},
		{`UPDATE periodic_definitions SET next_fire_at = ? WHERE id = ?`, []any{"2026-10-29 21:00:00 +0400 +04", def.ID}},
	} {
		if _, err := database.sqlDB.Exec(stmt.q, stmt.args...); err != nil {
			t.Fatalf("seed %q: %v", stmt.q, err)
		}
	}

	got, err := database.GetTask(tk.ID)
	if err != nil {
		t.Fatalf("GetTask: %v", err)
	}
	if got.StartedAt == nil || !got.StartedAt.Equal(want) {
		t.Errorf("StartedAt = %v, want %v", got.StartedAt, want)
	}
	steps, err := database.GetTaskStepRows(tk.ID)
	if err != nil {
		t.Fatalf("GetTaskStepRows: %v", err)
	}
	if ca := steps["plan"].CompletedAt; !ca.Valid || !ca.Time.Equal(want) {
		t.Errorf("step CompletedAt = %v, want %v", ca, want)
	}
	gotTrack, err := database.GetTrack(tr.ID)
	if err != nil {
		t.Fatalf("GetTrack: %v", err)
	}
	if !gotTrack.UpdatedAt.Equal(want) {
		t.Errorf("track UpdatedAt = %v, want %v", gotTrack.UpdatedAt, want)
	}
	gotDef, err := database.GetPeriodicByID(def.ID)
	if err != nil {
		t.Fatalf("GetPeriodicByID: %v", err)
	}
	if wantFire := time.Date(2026, 10, 29, 17, 0, 0, 0, time.UTC); !gotDef.NextFireAt.Equal(wantFire) {
		t.Errorf("NextFireAt = %v, want %v", gotDef.NextFireAt, wantFire)
	}
}

func TestMigrateV28NormalizesLegacyTimestamps(t *testing.T) {
	database := openTestDB(t)
	proj, tk := newTimestampTask(t, database)
	_, tk2 := newTimestampTask(t, database)
	if err := database.CreateTaskStep(tk.ID, "plan"); err != nil {
		t.Fatalf("CreateTaskStep: %v", err)
	}
	tr, err := database.CreateTrack(&proj.ID, "Track", "track", "", "", "", nil)
	if err != nil {
		t.Fatalf("CreateTrack: %v", err)
	}
	def, err := database.UpsertPeriodicDef(proj.ID, "nightly", "@daily", "", "default", "", "", false, time.Now().Add(24*time.Hour))
	if err != nil {
		t.Fatalf("UpsertPeriodicDef: %v", err)
	}
	var stepRowID int64
	if err := database.sqlDB.QueryRow(`SELECT rowid FROM task_steps WHERE task_id = ?`, tk.ID).Scan(&stepRowID); err != nil {
		t.Fatalf("task_steps rowid: %v", err)
	}

	due := time.Now().Add(-time.Hour).In(time.FixedZone("+04", 4*3600))
	dueLegacy := due.Format("2006-01-02 15:04:05.999999999 -0700 MST")

	type cell struct {
		table, column string
		rowid         int64
		seed          any // nil seeds NULL
		want          any // string = exact raw text; time.Time = converted instant
	}
	cells := []cell{
		{"tasks", "started_at", tk.ID, "2026-05-24 06:23:30.304661 +0400 +04 m=+9945.815799418", "2026-05-24 02:23:30.304661+00:00"},
		{"tasks", "updated_at", tk.ID, "2026-05-24 11:23:30.5 +0900 JST m=+1.0", time.Date(2026, 5, 24, 2, 23, 30, 500000000, time.UTC)},
		{"tasks", "completed_at", tk.ID, "2026-05-24 06:23:30 +0400 +04", time.Date(2026, 5, 24, 2, 23, 30, 0, time.UTC)},
		{"tasks", "hibernated_at", tk.ID, "2026-05-24 11:23:30.25+09:00", time.Date(2026, 5, 24, 2, 23, 30, 250000000, time.UTC)},
		{"task_steps", "started_at", stepRowID, "2026-05-24T02:23:30.123Z", time.Date(2026, 5, 24, 2, 23, 30, 123000000, time.UTC)},
		{"task_steps", "completed_at", stepRowID, nil, nil},
		{"tasks", "created_at", tk.ID, "2026-05-24 02:23:30", "2026-05-24 02:23:30"},
		{"tasks", "started_at", tk2.ID, "not-a-time", "not-a-time"},
		{"tracks", "updated_at", tr.ID, "2026-05-24 11:23:30.304661 +0900 JST m=+12.5", "2026-05-24 02:23:30.304661+00:00"},
		{"periodic_definitions", "next_fire_at", def.ID, dueLegacy, due.UTC().Format(storedTimeLayout)},
	}
	for _, c := range cells {
		q := fmt.Sprintf(`UPDATE %s SET %s = ? WHERE rowid = ?`, c.table, c.column)
		if _, err := database.sqlDB.Exec(q, c.seed, c.rowid); err != nil {
			t.Fatalf("seed %s.%s: %v", c.table, c.column, err)
		}
	}

	if _, err := database.sqlDB.Exec(`UPDATE schema_version SET version = 27`); err != nil {
		t.Fatalf("roll back schema_version: %v", err)
	}
	if err := database.migrate(); err != nil {
		t.Fatalf("migrate: %v", err)
	}
	var version int
	if err := database.sqlDB.QueryRow(`SELECT MAX(version) FROM schema_version`).Scan(&version); err != nil {
		t.Fatalf("read schema version: %v", err)
	}
	if version != latestSchemaVersion {
		t.Errorf("schema_version = %d, want %d", version, latestSchemaVersion)
	}

	for _, c := range cells {
		raw := rawTime(t, database, c.table, c.column, c.rowid)
		switch want := c.want.(type) {
		case nil:
			if raw.Valid {
				t.Errorf("%s.%s = %q, want NULL", c.table, c.column, raw.String)
			}
		case string:
			if raw.String != want {
				t.Errorf("%s.%s = %q, want %q", c.table, c.column, raw.String, want)
			}
		case time.Time:
			if !canonicalTimeRe.MatchString(raw.String) {
				t.Errorf("%s.%s = %q, want UTC canonical form", c.table, c.column, raw.String)
				continue
			}
			parsed, err := time.Parse(storedTimeLayout, raw.String)
			if err != nil || !parsed.Equal(want) {
				t.Errorf("%s.%s = %q (%v), want instant %v", c.table, c.column, raw.String, err, want)
			}
		}
		if raw.Valid && raw.String != "not-a-time" && !julianDayNotNull(t, database, c.table, c.column, c.rowid) {
			t.Errorf("julianday(%s.%s) is NULL for %q", c.table, c.column, raw.String)
		}
	}

	dueDefs, err := database.ListDuePeriodics(time.Now())
	if err != nil {
		t.Fatalf("ListDuePeriodics: %v", err)
	}
	found := false
	for _, d := range dueDefs {
		found = found || d.ID == def.ID
	}
	if !found {
		t.Error("ListDuePeriodics did not return the migrated past-due definition")
	}

	snapshot := func() map[string]string {
		out := map[string]string{}
		for _, c := range cells {
			out[fmt.Sprintf("%s.%s.%d", c.table, c.column, c.rowid)] = rawTime(t, database, c.table, c.column, c.rowid).String
		}
		return out
	}
	before := snapshot()
	if err := migrateV28(database); err != nil {
		t.Fatalf("second migrateV28: %v", err)
	}
	for k, v := range snapshot() {
		if before[k] != v {
			t.Errorf("second migrateV28 changed %s: %q -> %q", k, before[k], v)
		}
	}
}

// timeColumns must list every date/time column in the schema, or migrateV28
// leaves that column's legacy text in place.
func TestTimeColumnsCoverSchema(t *testing.T) {
	database := openTestDB(t)
	tables, err := database.sqlDB.Query(`SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'`)
	if err != nil {
		t.Fatalf("list tables: %v", err)
	}
	var names []string
	for tables.Next() {
		var name string
		if err := tables.Scan(&name); err != nil {
			t.Fatalf("scan table: %v", err)
		}
		names = append(names, name)
	}
	if err := tables.Err(); err != nil {
		t.Fatalf("list tables: %v", err)
	}
	tables.Close()

	inSchema := map[string]bool{}
	for _, table := range names {
		cols, err := database.sqlDB.Query(fmt.Sprintf(`SELECT name, type FROM pragma_table_info('%s')`, table))
		if err != nil {
			t.Fatalf("table_info %s: %v", table, err)
		}
		for cols.Next() {
			var name, typ string
			if err := cols.Scan(&name, &typ); err != nil {
				t.Fatalf("scan column: %v", err)
			}
			switch strings.ToUpper(typ) {
			case "DATE", "DATETIME", "TIMESTAMP":
				inSchema[table+"."+name] = true
			}
		}
		cols.Close()
	}

	listed := map[string]bool{}
	for _, c := range timeColumns {
		listed[c.table+"."+c.column] = true
	}
	for k := range inSchema {
		if !listed[k] {
			t.Errorf("time column %s missing from timeColumns", k)
		}
	}
	for k := range listed {
		if !inSchema[k] {
			t.Errorf("timeColumns lists %s, which is not a time column in the schema", k)
		}
	}
}

// Every listed column is rewritten, not only the ones seeded above.
func TestMigrateV28RewritesEveryTimeColumn(t *testing.T) {
	database := openTestDB(t)
	proj, tk := newTimestampTask(t, database)
	if err := database.CreateTaskStep(tk.ID, "plan"); err != nil {
		t.Fatalf("CreateTaskStep: %v", err)
	}
	if _, err := database.CreateTrack(&proj.ID, "Track", "track", "", "", "", nil); err != nil {
		t.Fatalf("CreateTrack: %v", err)
	}
	if _, err := database.UpsertPeriodicDef(proj.ID, "nightly", "@daily", "", "default", "", "", false, time.Now()); err != nil {
		t.Fatalf("UpsertPeriodicDef: %v", err)
	}
	for _, q := range []string{
		`INSERT INTO chats (task_id, session_id) VALUES (?, 's')`,
		`INSERT INTO task_published_items (task_id, step_name, items_json) VALUES (?, 'plan', '[]')`,
	} {
		if _, err := database.sqlDB.Exec(q, tk.ID); err != nil {
			t.Fatalf("seed %q: %v", q, err)
		}
	}

	const legacy = "2026-05-24 06:23:30.304661 +0400 +04 m=+9945.815799418"
	for _, c := range timeColumns {
		if _, err := database.sqlDB.Exec(fmt.Sprintf(`UPDATE %s SET %s = ?`, c.table, c.column), legacy); err != nil {
			t.Fatalf("seed %s.%s: %v", c.table, c.column, err)
		}
	}
	if err := migrateV28(database); err != nil {
		t.Fatalf("migrateV28: %v", err)
	}
	for _, c := range timeColumns {
		var n int
		q := fmt.Sprintf(`SELECT COUNT(*) FROM %[1]s WHERE CAST(%[2]s AS TEXT) IS NOT '2026-05-24 02:23:30.304661+00:00'`, c.table, c.column)
		if err := database.sqlDB.QueryRow(q).Scan(&n); err != nil {
			t.Fatalf("check %s.%s: %v", c.table, c.column, err)
		}
		if n != 0 {
			t.Errorf("%s.%s: %d rows not rewritten", c.table, c.column, n)
		}
	}
}
