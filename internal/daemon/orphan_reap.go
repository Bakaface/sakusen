package daemon

import (
	"errors"
	"log"
	"syscall"

	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/runner"
)

// processAlive reports whether pid exists. EPERM means it exists but belongs
// to someone else.
func processAlive(pid int) bool {
	err := syscall.Kill(pid, 0)
	return err == nil || errors.Is(err, syscall.EPERM)
}

// reapOrphanedAgentProcesses kills the process groups of agents a previous
// daemon left running, then forgets every recorded row. A group is signalled
// only when its leader is alive and its start time and PGID still match the
// record, so a reused PID is never killed. Verified groups share one
// TERM → grace → KILL pass, so startup waits one grace however many there are.
func (s *Server) reapOrphanedAgentProcesses() {
	rows, err := s.database.ListAgentProcesses()
	if err != nil {
		log.Printf("Warning: failed to list recorded agent processes: %v", err)
		return
	}
	prefixes := make([]string, len(rows))
	killed := make([]bool, len(rows))
	var pgids []int
	for i, p := range rows {
		if t, err := s.database.GetTask(p.TaskID); err == nil && t != nil {
			prefixes[i] = s.projectLogPrefix(t.ProjectID)
		}
		if reason := s.orphanMismatch(p); reason != "" {
			log.Printf("%sTask #%d: not killing agent process group %d (step %s): %s", prefixes[i], p.TaskID, p.PGID, p.StepName, reason)
			continue
		}
		killed[i] = true
		pgids = append(pgids, p.PGID)
	}
	runner.TerminateGroups(pgids)
	for i, p := range rows {
		if killed[i] {
			log.Printf("%sTask #%d: killed orphaned agent process group %d (step %s)", prefixes[i], p.TaskID, p.PGID, p.StepName)
		}
		if err := s.database.DeleteAgentProcess(p.TaskID, p.StepName); err != nil {
			log.Printf("%sWarning: task #%d: failed to delete agent process record for step %q: %v", prefixes[i], p.TaskID, p.StepName, err)
		}
	}
}

// orphanMismatch returns why the recorded group must not be signalled, or ""
// when it is verified as the one the record describes.
func (s *Server) orphanMismatch(p db.AgentProcess) string {
	if !s.procAlive(p.PID) {
		return "not running"
	}
	start, err := s.procStartTime(p.PID)
	if err != nil {
		return "cannot verify"
	}
	pgid, err := s.procPgid(p.PID)
	if err != nil {
		return "cannot verify"
	}
	if start != p.StartTime || pgid != p.PGID {
		return "pid reused"
	}
	if _, ok := runner.GroupSignalTarget(p.PGID, syscall.Getpgrp()); !ok {
		return "cannot verify"
	}
	return ""
}
