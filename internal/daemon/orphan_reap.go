package daemon

import (
	"errors"
	"log"
	"syscall"
	"time"

	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/runner"
)

const (
	orphanTermWait = 5 * time.Second
	orphanPollTick = 50 * time.Millisecond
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
// record, so a reused PID is never killed.
func (s *Server) reapOrphanedAgentProcesses() {
	rows, err := s.database.ListAgentProcesses()
	if err != nil {
		log.Printf("Warning: failed to list recorded agent processes: %v", err)
		return
	}
	for _, p := range rows {
		prefix := ""
		if t, err := s.database.GetTask(p.TaskID); err == nil && t != nil {
			prefix = s.projectLogPrefix(t.ProjectID)
		}
		if reason := s.orphanMismatch(p); reason != "" {
			log.Printf("%sTask #%d: not killing agent process group %d (step %s): %s", prefix, p.TaskID, p.PGID, p.StepName, reason)
		} else {
			killProcessGroup(p.PGID)
			log.Printf("%sTask #%d: killed orphaned agent process group %d (step %s)", prefix, p.TaskID, p.PGID, p.StepName)
		}
		if err := s.database.DeleteAgentProcess(p.TaskID, p.StepName); err != nil {
			log.Printf("%sWarning: task #%d: failed to delete agent process record for step %q: %v", prefix, p.TaskID, p.StepName, err)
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

// killProcessGroup sends SIGTERM to the group, waits for it to exit, and
// escalates to SIGKILL if any member is left.
func killProcessGroup(pgid int) {
	_ = syscall.Kill(-pgid, syscall.SIGTERM)
	deadline := time.Now().Add(orphanTermWait)
	for time.Now().Before(deadline) {
		if errors.Is(syscall.Kill(-pgid, 0), syscall.ESRCH) {
			return
		}
		time.Sleep(orphanPollTick)
	}
	_ = syscall.Kill(-pgid, syscall.SIGKILL)
}
