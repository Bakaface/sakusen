package workflow

import (
	"sync"
	"time"
)

// sleepJumpThreshold is how far wall time may outrun monotonic time, or how
// long a single gap between supervisor ticks may be, before it is treated as
// the machine having slept.
const sleepJumpThreshold = 60 * time.Second

// Reading is one clock sample. Mono only advances while the machine is awake
// (on macOS and Linux), Wall advances through sleep too; durations are
// measured on Mono.
type Reading struct {
	Wall time.Time
	Mono time.Duration
}

// Clock is the time source for step supervision.
type Clock interface {
	Now() Reading
}

var processStart = time.Now()

type realClock struct{}

func (realClock) Now() Reading {
	return Reading{Wall: time.Now().Round(0), Mono: time.Since(processStart)}
}

// RealClock returns the system clock.
func RealClock() Clock { return realClock{} }

// DetectClockJump returns how long the machine appears to have slept between
// two readings, or 0: wall time outrunning monotonic time, or a single
// monotonic gap, by more than sleepJumpThreshold.
func DetectClockJump(prev, now Reading) time.Duration {
	monoDelta := now.Mono - prev.Mono
	wallDelta := now.Wall.Sub(prev.Wall)
	switch {
	case wallDelta-monoDelta > sleepJumpThreshold:
		return wallDelta - monoDelta
	case monoDelta > sleepJumpThreshold:
		return monoDelta
	}
	return 0
}

// now reads the engine's clock; engines built without NewEngine use the real one.
func (e *Engine) now() Reading {
	if e.clock == nil {
		return realClock{}.Now()
	}
	return e.clock.Now()
}

// stepSupervisor tracks a running agent's idle timer and deadline, both on
// monotonic time, so a laptop lid closing does not expire a step on wake.
type stepSupervisor struct {
	idleTimeout time.Duration // 0 disables the idle check

	mu           sync.Mutex
	deadline     time.Duration // Mono; 0 means no deadline
	lastActivity time.Duration // Mono
	prevTick     Reading
}

func newStepSupervisor(now Reading, idleTimeout, timeout time.Duration) *stepSupervisor {
	s := &stepSupervisor{idleTimeout: idleTimeout, lastActivity: now.Mono, prevTick: now}
	if timeout > 0 {
		s.deadline = now.Mono + timeout
	}
	return s
}

// Activity records agent output observed at now.
func (s *stepSupervisor) Activity(now Reading) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if now.Mono > s.lastActivity {
		s.lastActivity = now.Mono
	}
}

// Tick checks both timers at now. jump is non-zero when a sleep was detected
// since the previous tick; the idle timer then restarts. The deadline moves
// later only by a monotonic tick gap over sleepJumpThreshold: a sleep seen as
// wall time outrunning monotonic time is already excluded from the Mono
// deadline.
func (s *stepSupervisor) Tick(now Reading) (jump time.Duration, idleExpired, deadlineExpired bool) {
	s.mu.Lock()
	defer s.mu.Unlock()
	jump = DetectClockJump(s.prevTick, now)
	monoGap := now.Mono - s.prevTick.Mono
	s.prevTick = now
	if jump > 0 {
		s.lastActivity = now.Mono
	}
	if s.deadline > 0 && monoGap > sleepJumpThreshold {
		s.deadline += monoGap
	}
	idleExpired = s.idleTimeout > 0 && now.Mono-s.lastActivity >= s.idleTimeout
	deadlineExpired = s.deadline > 0 && now.Mono >= s.deadline
	return jump, idleExpired, deadlineExpired
}
