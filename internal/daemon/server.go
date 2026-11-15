package daemon

import (
	"bufio"
	"context"
	"errors"
	"fmt"
	"io/fs"
	"log"
	"math/rand/v2"
	"net"
	"os"
	"os/signal"
	"runtime"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"time"

	"path/filepath"

	"github.com/Bakaface/sakusen/internal/agent"
	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/db"
	gitpkg "github.com/Bakaface/sakusen/internal/git"
	"github.com/Bakaface/sakusen/internal/merge"
	"github.com/Bakaface/sakusen/internal/notify"
	"github.com/Bakaface/sakusen/internal/runner"
	"github.com/Bakaface/sakusen/internal/task"
	"github.com/Bakaface/sakusen/internal/tmux"
	"github.com/Bakaface/sakusen/internal/workflow"
)

const (
	// agentShutdownGracePeriod is the time allowed for agents to finish before force-stopping on shutdown.
	agentShutdownGracePeriod = 30 * time.Second

	// scannerBufferSize is the max message size accepted on the Unix socket (10MB).
	scannerBufferSize = 10 * 1024 * 1024
)

type projectContext struct {
	cfg *config.Config
	// baseCfg is cfg before dynamic workflows were injected.
	baseCfg       *config.Config
	engine        *workflow.Engine
	repoRoot      string
	repo          *gitpkg.Repo // git operations scoped to repoRoot / task worktrees
	configModTime time.Time    // zero = no .sakusen.yml at load time
	// tracksFingerprint is a cheap freshness signal over the project's
	// .sakusen/tracks tree and the global ~/.sakusen/tracks tree
	// ("maxMtimeUnixNano:fileCount", "" when neither exists). Without it,
	// track workflow files created at runtime would never be picked up —
	// the config cache invalidates only on .sakusen.yml mtime otherwise.
	tracksFingerprint string
	// globalConfigFingerprint is the same kind of signal over the global
	// config files (globalConfigFingerprint()), so edits to ~/.sakusen.yml —
	// agents, aliases, global workflows' wiring — reach already-cached
	// projects without a daemon restart.
	globalConfigFingerprint string
	// workflowsFingerprint covers the file-based workflow dirs
	// (workflowsFingerprint()), so editing, adding or deleting a global or
	// project .sakusen/workflows/*.yml reaches already-cached projects.
	workflowsFingerprint string
	// dynamicGeneration is the project's dynamic workflow counter read before
	// the definitions in cfg were listed.
	dynamicGeneration uint64
	// loadErr is the config.LoadForProject failure that made cfg fall back to
	// the daemon defaults; nil when the project config loaded.
	loadErr error
}

type Server struct {
	cfg      *config.Config
	listener net.Listener
	manager  *agent.Manager
	database taskStore
	notifier *notify.Notifier

	projectsMu sync.RWMutex
	projects   map[int64]*projectContext

	// mergeLocks hands out per-repo merge serializers. Owned here so the lock
	// survives engine reconstruction (the merge invariant is per-repo, not
	// per-engine).
	mergeLocks *merge.Locks

	mu           sync.RWMutex
	clients      map[net.Conn]bool
	subscribers  map[net.Conn]bool
	tmuxActivity map[int64]string

	// tmuxAutoState tracks per-task auto-advance bookkeeping for tasks
	// in StatusTmux. Lives behind mu. Entries are populated as the tmux
	// monitor observes activity / sentinels and cleared when the task
	// leaves StatusTmux (the daemon kills the session, or the user
	// finalizes the task manually).
	tmuxAutoState map[int64]*tmuxAutoEntry

	// enginePaused records tasks the workflow engine explicitly paused at an
	// approval gate during their current agent run (set via the engine's pause
	// callback, wired in getProjectContext). Lives behind mu. Consumed by
	// onAgentStateChange when the agent completes: a pause-looking DB status
	// WITHOUT this signal means the status was overwritten by a concurrent
	// request while the agent ran, and finalization must proceed rather than
	// stranding the task. Kept on the Server (not the Engine) because engines
	// are reconstructed on .sakusen.yml changes.
	enginePaused map[int64]bool

	// taskFlowLocks serializes user/daemon-driven lifecycle transitions
	// (advance, continue-from-pause) per task. Guarded by taskFlowMu. Without
	// it, two concurrent requests can both observe StatusTmux and race into
	// StartAgent; the loser's error path then corrupts the task status (the
	// 2026-07-13 task #220 incident).
	taskFlowMu    sync.Mutex
	taskFlowLocks map[int64]*sync.Mutex

	// workdirWaits maps a pending exclusive_workdir task → the task ID holding
	// its working tree (see workdirHolder). Guarded by workdirMu. Transient:
	// it only dedupes the wait log and feeds TaskInfo.WorkdirHeldBy.
	workdirMu    sync.Mutex
	workdirWaits map[int64]int64

	// verifyFixMu serializes find-or-create of a project's verify fix task.
	verifyFixMu sync.Mutex

	// periodicMu guards periodicReconciled and periodicAliasLogged.
	periodicMu sync.Mutex
	// periodicReconciled maps projectID → the .sakusen.yml mod-time at the last
	// successful routine reconcile. The scheduler uses it to skip reconciling
	// projects whose config has not changed since the previous pass.
	periodicReconciled map[int64]time.Time
	// periodicAliasLogged records alias project rows already reported, so the
	// "routines disabled" log fires once per alias rather than every tick.
	periodicAliasLogged map[int64]bool

	// periodicReconcileMu serializes the reconcile body itself. The scheduler
	// loop and handleListPeriodics can both call reconcilePeriodicsForProject
	// concurrently; without this, two callers racing on a brand-new entry both
	// observe ErrNoRows in the non-atomic UpsertPeriodicDef and both INSERT, so
	// the loser hits UNIQUE(project_id,name) and logs a spurious error. Held
	// across the (mod-time-gated, infrequent) DB writes — never with periodicMu.
	periodicReconcileMu sync.Mutex

	ctx    context.Context
	cancel context.CancelFunc
	wg     sync.WaitGroup

	shutdownOnce sync.Once

	// shuttingDown is set as shutdown's first act. While set the poller claims
	// nothing, and a cancelled agent or interrupted finalization leaves its
	// task resumable instead of failing it.
	shuttingDown atomic.Bool

	// shutdownDone is closed as the last statement of shutdown(), after the
	// database is closed and the pid/socket files are removed. Start() blocks
	// on it after wg.Wait() so process exit cannot preempt shutdown's tail:
	// shutdown() runs on a connection (or signal) goroutine and its first act —
	// closing the listener — unblocks the accept loop, so wg.Wait() returns
	// while shutdown() is still mid-flight (the sakusen#337 stale-pid race).
	shutdownDone chan struct{}

	// retryNow and retryRand supply the clock and backoff jitter for
	// automatic step retries; tests replace them.
	retryNow  func() time.Time
	retryRand func() float64

	// supervisionClock times tmux idle timeouts and restore backoff; tests
	// replace it.
	supervisionClock workflow.Clock

	// procAlive, procStartTime and procPgid probe a recorded agent process
	// before startup reaping signals its group; tests replace them.
	procAlive     func(pid int) bool
	procStartTime func(pid int) (string, error)
	procPgid      func(pid int) (int, error)

	// retryStopWait bounds a retry's wait for the run it cancels; tests
	// replace it.
	retryStopWait time.Duration
}

// tmuxAutoEntry holds the daemon's per-task state for tmux auto-advance.
//
// advancing is set true the moment the daemon decides to advance the
// task, so re-entrant ticks of the monitor loop don't fire StartAgent
// twice while ResumeAfterApproval is still spinning up. Cleared when
// the task leaves StatusTmux.
// atPrompt records that the agent inside the session has finished a turn and
// is parked at its prompt, as opposed to stalled mid-turn — the pane hash
// alone cannot tell those apart (see maybeAutoAdvance). It is set when a
// turn-end sentinel is observed, and cleared whenever the pane starts
// repainting again.
//
// atPromptOnIdle defers that mark to the session's first idle transition. Set
// for sessions resumed at daemon startup, which nobody is typing into: once
// the resumed conversation settles it is parked at its prompt. Sessions woken
// on attach are never marked this way — the user may start a turn before the
// pane first settles, and a pane briefly static mid-turn would then read as
// parked.
//
// idleSince is when the monitor last saw activity go idle, zeroed on the
// transition back to wip. Both feed hibernation eligibility and are
// in-memory only: a daemon restart re-derives them from the next few ticks.
//
// The remaining fields supervise autonomous tmux steps (tmux_supervise.go),
// on supervisionClock readings: activityAt is the latest of a non-idle
// reading, a turn-end sentinel and a session (re)start; prevTick feeds sleep
// detection; lastRestoreAt and restoreDelay space restores by the retry
// backoff; idleLogged limits the "no resumable session" line to once per idle
// period; stepName is the step those fields belong to.
type tmuxAutoEntry struct {
	advancing      bool
	atPrompt       bool
	atPromptOnIdle bool
	idleSince      time.Time

	activityAt    workflow.Reading
	prevTick      workflow.Reading
	lastRestoreAt workflow.Reading
	restoreDelay  time.Duration
	idleLogged    bool
	stepName      string
}

func NewServer(cfg *config.Config, database taskStore) *Server {
	ctx, cancel := context.WithCancel(context.Background())
	notifier := notify.New(&cfg.Notifications)
	return &Server{
		cfg:                 cfg,
		database:            database,
		manager:             agent.NewManager(cfg.MaxWorkers, config.DefaultOutputBufferLines),
		notifier:            notifier,
		projects:            make(map[int64]*projectContext),
		mergeLocks:          merge.NewLocks(),
		clients:             make(map[net.Conn]bool),
		subscribers:         make(map[net.Conn]bool),
		tmuxActivity:        make(map[int64]string),
		tmuxAutoState:       make(map[int64]*tmuxAutoEntry),
		enginePaused:        make(map[int64]bool),
		taskFlowLocks:       make(map[int64]*sync.Mutex),
		periodicReconciled:  make(map[int64]time.Time),
		periodicAliasLogged: make(map[int64]bool),
		workdirWaits:        make(map[int64]int64),
		ctx:                 ctx,
		cancel:              cancel,
		shutdownDone:        make(chan struct{}),
		retryNow:            time.Now,
		retryRand:           rand.Float64,
		supervisionClock:    workflow.RealClock(),
		procAlive:           processAlive,
		procStartTime:       runner.ProcessStartTime,
		procPgid:            syscall.Getpgid,
		retryStopWait:       retryStopTimeout,
	}
}

// tmuxAutoEntryFor returns the per-task tmux state entry, creating it if this
// is the first tick that needs one. Callers MUST hold s.mu for writing.
func (s *Server) tmuxAutoEntryFor(taskID int64) *tmuxAutoEntry {
	entry, ok := s.tmuxAutoState[taskID]
	if !ok {
		entry = &tmuxAutoEntry{}
		s.tmuxAutoState[taskID] = entry
	}
	return entry
}

// markTmuxAtPrompt records that a task's interactive agent is parked at its
// prompt (see tmuxAutoEntry.atPrompt).
func (s *Server) markTmuxAtPrompt(taskID int64) {
	s.mu.Lock()
	s.tmuxAutoEntryFor(taskID).atPrompt = true
	s.mu.Unlock()
}

// markTmuxAtPromptOnIdle defers the at-prompt mark to the task's next idle
// transition (see tmuxAutoEntry.atPromptOnIdle).
func (s *Server) markTmuxAtPromptOnIdle(taskID int64) {
	s.mu.Lock()
	s.tmuxAutoEntryFor(taskID).atPromptOnIdle = true
	s.mu.Unlock()
}

// markEnginePaused is the Engine pause callback (see Server.enginePaused).
// Runs synchronously on the runner goroutine right before the engine writes
// the pause status, so by the time the agent completes the signal is in place.
func (s *Server) markEnginePaused(taskID int64) {
	s.mu.Lock()
	s.enginePaused[taskID] = true
	s.mu.Unlock()
}

// consumeEnginePaused reports whether the engine paused this task during its
// current agent run, clearing the signal so it can't leak into a later run.
func (s *Server) consumeEnginePaused(taskID int64) bool {
	s.mu.Lock()
	paused := s.enginePaused[taskID]
	delete(s.enginePaused, taskID)
	s.mu.Unlock()
	return paused
}

// taskFlowLock returns the per-task mutex serializing lifecycle transitions
// (see Server.taskFlowLocks). Locks are created on demand and never removed:
// one mutex per task ever touched is negligible, and removal would reintroduce
// the very race this exists to close.
func (s *Server) taskFlowLock(taskID int64) *sync.Mutex {
	s.taskFlowMu.Lock()
	defer s.taskFlowMu.Unlock()
	mu, ok := s.taskFlowLocks[taskID]
	if !ok {
		mu = &sync.Mutex{}
		s.taskFlowLocks[taskID] = mu
	}
	return mu
}

// getProjectContext lazy-loads and caches per-project config (.sakusen.yml) and
// the workflow Engine bound to it. Callers MUST route through this function —
// every site in internal/daemon/ does, and the only direct config.LoadForProject
// call lives below.
//
// Design note (audited 2026-05, sakusen#62): this is a private method, not a
// ProjectContextStore module. The two direct reads of s.projects elsewhere are
// intentional and would survive extraction — broadcast.go's taskToInfo() peeks
// the map without triggering a load (a serializer should not issue DB queries),
// and shutdown() iterates the live cache to kill tmux sessions. There is no
// second adapter today (tests prime the real cache via this method), so
// promoting the seam to an exported module + interface would be one-adapter
// indirection without leverage. The natural cache key is projectID (carried on
// every *task.Task), not repoRoot, so the conventional Store.Get(repoRoot)
// shape would push an extra DB lookup into callers. Invalidation lives below
// via five freshness signals — the .sakusen.yml mtime, tracksFingerprint,
// globalConfigFingerprint, workflowsFingerprint (global and project
// .sakusen/workflows/ files) and the dynamic workflow generation — so no
// handler needs an Invalidate() API.
// Concurrent first-time loads can race, but the duplicated work is a YAML parse
// and the loser's *projectContext is GC'd — per-repo merge locks (now owned by
// internal/merge) are keyed independently, so merge serialization survives the
// race. Revisit only if a second adapter (in-memory fake, alternate backing
// store, cross-process cache) appears.
func (s *Server) getProjectContext(projectID int64) (*projectContext, error) {
	s.projectsMu.RLock()
	if pc, ok := s.projects[projectID]; ok {
		s.projectsMu.RUnlock()

		// Check if .sakusen.yml has changed since we cached
		configPath := filepath.Join(pc.repoRoot, ".sakusen.yml")
		info, statErr := os.Stat(configPath)
		fresh := false
		switch {
		case statErr == nil && !pc.configModTime.IsZero():
			fresh = info.ModTime().Equal(pc.configModTime)
		case statErr != nil && pc.configModTime.IsZero():
			fresh = true // was absent, still absent
		}
		// Second freshness signal: the track-workflow trees. Either signal
		// differing evicts and reloads.
		if fresh && tracksFingerprint(pc.repoRoot) != pc.tracksFingerprint {
			fresh = false
		}
		// Third: the global config files every project inherits.
		if fresh && globalConfigFingerprint() != pc.globalConfigFingerprint {
			fresh = false
		}
		// Fourth: the global and project file-based workflow dirs.
		if fresh && workflowsFingerprint(pc.repoRoot) != pc.workflowsFingerprint {
			fresh = false
		}
		// Fifth: the dynamic workflows of the project's non-terminal tasks.
		if fresh && s.database.DynamicWorkflowGeneration(projectID) != pc.dynamicGeneration {
			fresh = false
		}
		if fresh {
			return pc, nil
		}
		// Config changed — evict and fall through to reload
		s.projectsMu.Lock()
		delete(s.projects, projectID)
		s.projectsMu.Unlock()
		log.Printf("Config changed for project %d (%s), reloading", projectID, pc.repoRoot)
	} else {
		s.projectsMu.RUnlock()
	}

	proj, err := s.database.GetProject(projectID)
	if err != nil {
		return nil, fmt.Errorf("failed to get project: %w", err)
	}

	projCfg, loadErr := config.LoadForProject(proj.Path)
	if loadErr != nil {
		log.Printf("Warning: failed to load config for project %s, using defaults: %v", proj.Path, loadErr)
		projCfg = s.cfg
	}

	// Read before listing, so an insert landing in between forces a rebuild.
	dynamicGeneration := s.database.DynamicWorkflowGeneration(projectID)
	dynamicRows, err := s.database.ListActiveDynamicWorkflows(projectID)
	if err != nil {
		return nil, fmt.Errorf("failed to list dynamic workflows: %w", err)
	}
	baseCfg := projCfg
	// Not projectLogPrefix: it resolves through this function.
	logPrefix := ""
	if proj.Name != "" {
		logPrefix = "[" + proj.Name + "] "
	}
	projCfg = withDynamicWorkflows(logPrefix, baseCfg, proj.Path, dynamicRows)

	// Stat config file for future invalidation checks
	var modTime time.Time
	configPath := filepath.Join(proj.Path, ".sakusen.yml")
	if info, err := os.Stat(configPath); err == nil {
		modTime = info.ModTime()
	}

	engine := workflow.NewEngine(projCfg, s.database, s.notifier, proj.Path, s.mergeLocks.For(proj.Path))
	// Wire the explicit pause signal so onAgentStateChange can distinguish a
	// genuine engine pause from a pause-looking status left behind by a
	// concurrent request. Re-wired here on every engine (re)construction so
	// config reloads don't drop the signal path.
	engine.SetPauseCallback(s.markEnginePaused)
	engine.SetBranchSlots(s.manager)
	engine.SetFanoutHost(fanoutHost{s: s})
	engine.SetVerifyFixHost(verifyFixHost{s: s})
	engine.SetDynamicWorkflowHost(dynamicHost{s: s})

	pc := &projectContext{
		cfg:                     projCfg,
		baseCfg:                 baseCfg,
		dynamicGeneration:       dynamicGeneration,
		engine:                  engine,
		repoRoot:                proj.Path,
		repo:                    gitpkg.NewRepo(proj.Path),
		configModTime:           modTime,
		tracksFingerprint:       tracksFingerprint(proj.Path),
		globalConfigFingerprint: globalConfigFingerprint(),
		workflowsFingerprint:    workflowsFingerprint(proj.Path),
		loadErr:                 loadErr,
	}

	s.projectsMu.Lock()
	s.projects[projectID] = pc
	s.projectsMu.Unlock()

	return pc, nil
}

// globalConfigFingerprint returns "path:mtimeUnixNano" for each existing global
// config file (config.GlobalConfigPaths), joined by ";", or "" when none
// exists. Used by getProjectContext as a config-cache freshness signal.
func globalConfigFingerprint() string {
	var parts []string
	for _, p := range config.GlobalConfigPaths() {
		if info, err := os.Stat(p); err == nil {
			parts = append(parts, fmt.Sprintf("%s:%d", p, info.ModTime().UnixNano()))
		}
	}
	return strings.Join(parts, ";")
}

// workflowsFingerprint returns "maxMtimeUnixNano:entryCount" over the
// file-based workflow dirs config.WorkflowDirs(repoRoot) reports, or "" when
// none exists or holds anything. Each dir and each of its entries contribute
// their mtimes (a symlinked entry its target's); every entry counts, since the
// loader rejects any non-workflow entry and so any of them can change the load
// result. Used by getProjectContext as a config-cache freshness signal.
func workflowsFingerprint(repoRoot string) string {
	var maxMtime int64
	var entryCount int

	note := func(t time.Time) {
		if n := t.UnixNano(); n > maxMtime {
			maxMtime = n
		}
	}

	for _, dir := range config.WorkflowDirs(repoRoot) {
		info, err := os.Stat(dir)
		if err != nil || !info.IsDir() {
			continue
		}
		note(info.ModTime())
		entries, err := os.ReadDir(dir)
		if err != nil {
			continue
		}
		for _, entry := range entries {
			// Stat follows a symlinked workflow file to its target, so editing
			// the target is seen; a dangling link falls back to the lstat.
			if fi, err := os.Stat(filepath.Join(dir, entry.Name())); err == nil {
				note(fi.ModTime())
			} else if fi, err := entry.Info(); err == nil {
				note(fi.ModTime())
			}
			entryCount++
		}
	}

	if maxMtime == 0 && entryCount == 0 {
		return ""
	}
	return fmt.Sprintf("%d:%d", maxMtime, entryCount)
}

// tracksFingerprint returns "maxMtimeUnixNano:fileCount" over the project's
// .sakusen/tracks tree and the global ~/.sakusen/tracks tree, or "" when neither
// exists / contains anything. The walk is shallow and deterministic: each
// tracks dir, each slug-dir entry, each <slug>/workflows dir, and each
// .yml/.yaml file inside it contribute their mtimes; only workflow files count
// toward fileCount (so deletions are caught by the count component even when
// max-mtime doesn't move). Used by getProjectContext as a second config-cache
// freshness signal alongside the .sakusen.yml mtime.
func tracksFingerprint(repoRoot string) string {
	var maxMtime int64
	var fileCount int

	note := func(t time.Time) {
		if n := t.UnixNano(); n > maxMtime {
			maxMtime = n
		}
	}

	scanTracksDir := func(dir string) {
		info, err := os.Stat(dir)
		if err != nil || !info.IsDir() {
			return
		}
		note(info.ModTime())
		entries, err := os.ReadDir(dir)
		if err != nil {
			return
		}
		for _, entry := range entries {
			if !entry.IsDir() {
				continue
			}
			wfDir := filepath.Join(dir, entry.Name(), "workflows")
			wfInfo, err := os.Stat(wfDir)
			if err != nil || !wfInfo.IsDir() {
				continue
			}
			note(wfInfo.ModTime())
			files, err := os.ReadDir(wfDir)
			if err != nil {
				continue
			}
			for _, f := range files {
				ext := filepath.Ext(f.Name())
				if ext != ".yml" && ext != ".yaml" {
					continue
				}
				if fi, err := f.Info(); err == nil {
					note(fi.ModTime())
				}
				fileCount++
			}
		}
	}

	if repoRoot != "" {
		scanTracksDir(filepath.Join(repoRoot, ".sakusen", "tracks"))
	}
	if home, err := os.UserHomeDir(); err == nil {
		scanTracksDir(filepath.Join(home, ".sakusen", "tracks"))
	}

	if maxMtime == 0 && fileCount == 0 {
		return ""
	}
	return fmt.Sprintf("%d:%d", maxMtime, fileCount)
}

// projectLogPrefix returns a "[projectname] " prefix for log messages.
// If the project name cannot be resolved, it returns an empty string.
func (s *Server) projectLogPrefix(projectID int64) string {
	if pc, err := s.getProjectContext(projectID); err == nil && pc.cfg.Project.Name != "" {
		return "[" + pc.cfg.Project.Name + "] "
	}
	if proj, err := s.database.GetProject(projectID); err == nil && proj.Name != "" {
		return "[" + proj.Name + "] "
	}
	return ""
}

func (s *Server) getProjectDataDir(t *task.Task) string {
	pc, err := s.getProjectContext(t.ProjectID)
	if err != nil {
		return config.GetGlobalDataDir()
	}
	return filepath.Join(pc.repoRoot, ".sakusen")
}

func (s *Server) getProjectRepoRoot(t *task.Task) string {
	pc, err := s.getProjectContext(t.ProjectID)
	if err != nil {
		return ""
	}
	return pc.repoRoot
}

// Start runs the daemon until shutdown. Startup order: dirs → single-instance
// guard (claimSocket) → PID file → socket. A live daemon on the socket makes
// Start return ErrAlreadyRunning without touching its PID file or socket.
func (s *Server) Start() error {
	if err := s.cfg.EnsureDirs(); err != nil {
		return fmt.Errorf("failed to create directories: %w", err)
	}

	if err := claimSocket(s.cfg.SocketPath, s.cfg.PidFile); err != nil {
		return err
	}

	if err := s.writePidFile(); err != nil {
		return fmt.Errorf("failed to write pid file: %w", err)
	}

	listener, err := net.Listen("unix", s.cfg.SocketPath)
	if err != nil {
		return fmt.Errorf("failed to listen on socket: %w", err)
	}
	s.listener = listener

	s.manager.SetStateChangeCallback(s.onAgentStateChange)

	if err := s.recoverOrphanedTasks(); err != nil {
		log.Printf("Warning: failed to recover orphaned tasks: %v", err)
	}

	s.checkPeriodicCatchup()

	sigChan := make(chan os.Signal, 1)
	signal.Notify(sigChan, syscall.SIGINT, syscall.SIGTERM)

	go func() {
		sig := <-sigChan
		log.Printf("Received signal %q (pid=%d, ppid=%d)", sig, os.Getpid(), os.Getppid())
		s.Shutdown()
	}()

	s.wg.Add(1)
	go s.acceptLoop()

	s.wg.Add(1)
	go s.taskPollerLoop()

	s.wg.Add(1)
	go s.tmuxMonitorLoop()

	s.wg.Add(1)
	go s.periodicSchedulerLoop()

	log.Printf("Daemon started, listening on %s (pid=%d, ppid=%d)", s.cfg.SocketPath, os.Getpid(), os.Getppid())

	s.wg.Wait()

	// The loops above all exit only because shutdown() closed the listener /
	// canceled the context, so a shutdown is guaranteed to be in flight here.
	// Wait for its tail (DB close, pid/socket removal, "Daemon stopped" log)
	// to finish before returning and letting the process exit.
	<-s.shutdownDone

	return nil
}

func (s *Server) acceptLoop() {
	defer s.wg.Done()

	for {
		conn, err := s.listener.Accept()
		if err != nil {
			if errors.Is(err, net.ErrClosed) {
				return
			}
			select {
			case <-s.ctx.Done():
				return
			default:
				log.Printf("Accept error: %v", err)
				continue
			}
		}

		s.mu.Lock()
		s.clients[conn] = true
		s.mu.Unlock()

		go s.handleConnection(conn)
	}
}

func (s *Server) handleConnection(conn net.Conn) {
	log.Printf("daemon: connection accepted (conn=%p)", conn)
	defer func() {
		s.mu.Lock()
		delete(s.clients, conn)
		delete(s.subscribers, conn)
		s.mu.Unlock()
		_ = conn.Close()
	}()

	scanner := bufio.NewScanner(conn)
	scanner.Buffer(make([]byte, 0, 1024*1024), scannerBufferSize)
	for scanner.Scan() {
		msg, err := DecodeMessage(scanner.Bytes())
		if err != nil {
			s.sendError(conn, "invalid message format")
			continue
		}

		s.handleMessage(conn, msg)
	}

	// Connection-lifecycle logging — without this, broken-pipe symptoms are
	// impossible to root-cause from post-hoc state (see sakusen-102).
	if err := scanner.Err(); err != nil {
		log.Printf("daemon: connection closed with scanner error (conn=%p): %v", conn, err)
	} else {
		log.Printf("daemon: connection closed (EOF) (conn=%p)", conn)
	}
}

func (s *Server) handleMessage(conn net.Conn, msg *Message) {
	switch msg.Type {
	case MsgPing:
		_ = s.sendMessage(conn, MsgPong, nil)

	case MsgListAgents:
		s.handleListAgents(conn)

	case MsgListTasks:
		var req ListTasksRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleListTasks(conn, req)

	case MsgStartAgent:
		var req StartAgentRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleStartAgent(conn, req)

	case MsgStopAgent:
		var req StopAgentRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleStopAgent(conn, req)

	case MsgSubscribe:
		s.handleSubscribe(conn)

	case MsgUnsubscribe:
		s.handleUnsubscribe(conn)

	case MsgGetOutput:
		var req GetOutputRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleGetOutput(conn, req)

	case MsgGetTask:
		var req GetTaskRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleGetTask(conn, req)

	case MsgRetryTask:
		var req RetryTaskRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleRetryTask(conn, req)

	case MsgRetryMerge:
		var req RetryMergeRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleRetryMerge(conn, req)

	case MsgGetLogs:
		var req GetLogsRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleGetLogs(conn, req)

	case MsgCreateTask:
		var req CreateTaskRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleCreateTask(conn, req)

	case MsgContinueTask:
		var req ContinueTaskRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleContinueTask(conn, req)

	case MsgWakeTask:
		var req WakeTaskRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleWakeTask(conn, req)

	case MsgAdvanceTask:
		var req AdvanceTaskRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleAdvanceTask(conn, req)

	case MsgDeleteTask:
		var req DeleteTaskRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleDeleteTask(conn, req)

	case MsgUpdatePriority:
		var req UpdatePriorityRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleUpdatePriority(conn, req)

	case MsgUpdateField:
		var req UpdateFieldRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleUpdateField(conn, req)

	case MsgUpdateNotBefore:
		var req UpdateNotBeforeRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleUpdateNotBefore(conn, req)

	case MsgRevertTask:
		var req RevertTaskRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleRevertTask(conn, req)

	case MsgUpdateDependency:
		var req UpdateDependencyRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleUpdateDependency(conn, req)

	case MsgDetachBranch:
		var req DetachBranchRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleDetachBranch(conn, req)

	case MsgAttachBranch:
		var req AttachBranchRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleAttachBranch(conn, req)

	case MsgGetStepContexts:
		var req GetStepContextsRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleGetStepContexts(conn, req)

	case MsgGetTaskSteps:
		var req GetTaskStepsRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleGetTaskSteps(conn, req)

	case MsgUpdateStepContext:
		var req UpdateStepContextRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleUpdateStepContext(conn, req)

	case MsgUpdateActiveStepContext:
		var req UpdateActiveStepContextRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleUpdateActiveStepContext(conn, req)

	case MsgPublishItems:
		var req PublishItemsRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handlePublishItems(conn, req)

	case MsgListWorkflows:
		var req ListWorkflowsRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleListWorkflows(conn, req)

	case MsgStopTask:
		var req StopTaskRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleStopTask(conn, req)

	case MsgCleanup:
		var req CleanupRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleCleanup(conn, req)

	case MsgUpdateTaskWorkflow:
		var req UpdateTaskWorkflowRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleUpdateTaskWorkflow(conn, req)

	case MsgGetDynamicWorkflow:
		var req GetDynamicWorkflowRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleGetDynamicWorkflow(conn, req)

	case MsgCreateTasksAndWait:
		var req CreateTasksAndWaitRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleCreateTasksAndWait(conn, req)

	case MsgWaitForTasks:
		var req WaitForTasksRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleWaitForTasks(conn, req)

	case MsgListPeriodics:
		var req ListPeriodicsRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleListPeriodics(conn, req)

	case MsgGetPeriodic:
		var req GetPeriodicRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleGetPeriodic(conn, req)

	case MsgSetPeriodicPaused:
		var req SetPeriodicPausedRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleSetPeriodicPaused(conn, req)

	case MsgListPeriodicRuns:
		var req ListPeriodicRunsRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleListPeriodicRuns(conn, req)

	case MsgFirePeriodicNow:
		var req FirePeriodicNowRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleFirePeriodicNow(conn, req)

	case MsgListProjects:
		s.handleListProjects(conn)

	case MsgRemoveProject:
		var req RemoveProjectRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleRemoveProject(conn, req)

	case MsgCreateTrack:
		var req CreateTrackRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleCreateTrack(conn, req)

	case MsgGetTrack:
		var req GetTrackRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleGetTrack(conn, req)

	case MsgListTracks:
		var req ListTracksRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleListTracks(conn, req)

	case MsgSetTrackContext:
		var req SetTrackContextRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleSetTrackContext(conn, req)

	case MsgUpdateTaskTrackContext:
		var req UpdateTaskTrackContextRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleUpdateTaskTrackContext(conn, req)

	case MsgSetTrackDescription:
		var req SetTrackDescriptionRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleSetTrackDescription(conn, req)

	case MsgUpdateTaskTrackDescription:
		var req UpdateTaskTrackDescriptionRequest
		if err := msg.DecodePayload(&req); err != nil {
			s.sendError(conn, "invalid payload")
			return
		}
		s.handleUpdateTaskTrackDescription(conn, req)

	case MsgShutdown:
		s.mu.RLock()
		clientCount := len(s.clients)
		s.mu.RUnlock()
		log.Printf("Received MsgShutdown from socket client (conn=%p, total_clients=%d)", conn, clientCount)
		s.Shutdown()

	default:
		s.sendError(conn, "unknown message type")
	}
}

func (s *Server) Shutdown() {
	s.shutdownOnce.Do(s.shutdown)
}

func (s *Server) isShuttingDown() bool {
	return s.shuttingDown.Load()
}

func (s *Server) shutdown() {
	s.shuttingDown.Store(true)

	buf := make([]byte, 8192)
	n := runtime.Stack(buf, false)
	log.Printf("Shutting down daemon (pid=%d, ppid=%d)\nshutdown caller goroutine:\n%s", os.Getpid(), os.Getppid(), buf[:n])

	if s.listener != nil {
		_ = s.listener.Close()
	}

	s.manager.Shutdown(agentShutdownGracePeriod)

	// After the agents are cancelled, so a still-running engine cannot write
	// the task back to running over the reset.
	if s.database != nil {
		s.resetInterruptedTasks("daemon shutdown")
	}

	s.killTaskSessions()

	s.cancel()

	s.mu.Lock()
	for conn := range s.clients {
		_ = conn.Close()
	}
	s.mu.Unlock()

	if s.database != nil {
		if err := s.database.Close(); err != nil {
			log.Printf("Warning: failed to close database: %v", err)
		}
	}

	for _, path := range []string{s.cfg.PidFile, s.cfg.SocketPath} {
		if err := os.Remove(path); err != nil && !os.IsNotExist(err) {
			log.Printf("Warning: failed to remove %s: %v", path, err)
		}
	}

	log.Println("Daemon stopped")

	// Must be the last statement: Start() blocks on this channel so the
	// process cannot exit before the cleanup above has completed.
	close(s.shutdownDone)
}

// killTaskSessions tears down the tmux sessions of every registered project's
// tasks on shutdown. It must gate on tmux.ListTaskSessions rather than on the
// bare "<project>-" prefix: a project named "nexus" shares that prefix with
// unrelated user sessions such as "nexus-em", and a prefix-only sweep killed
// them on every daemon restart (sakusen#357).
func (s *Server) killTaskSessions() {
	s.projectsMu.RLock()
	defer s.projectsMu.RUnlock()

	for _, pc := range s.projects {
		sessions, err := tmux.ListTaskSessions(pc.cfg.Project.Name)
		if err != nil {
			continue
		}
		for _, sess := range sessions {
			if err := sess.Kill(); err != nil {
				log.Printf("Warning: failed to kill tmux session %s: %v", sess.Name, err)
			}
		}
	}
}

// ErrAlreadyRunning is returned by Start when another daemon is listening on
// the socket.
var ErrAlreadyRunning = errors.New("daemon already running")

// claimSocket is the single-instance guard. A socket that accepts a dial
// belongs to a live daemon; one that refuses connections, or a non-socket at
// the path, cannot be a live daemon and is removed (a stale PID file is simply
// overwritten by writePidFile). Any other probe error aborts without deleting
// anything.
func claimSocket(socketPath, pidFile string) error {
	conn, err := net.DialTimeout("unix", socketPath, time.Second)
	if err == nil {
		_ = conn.Close()
		pid := "unknown"
		if data, rerr := os.ReadFile(pidFile); rerr == nil && strings.TrimSpace(string(data)) != "" {
			pid = strings.TrimSpace(string(data))
		}
		return fmt.Errorf("%w (PID %s, socket %s)", ErrAlreadyRunning, pid, socketPath)
	}
	if errors.Is(err, fs.ErrNotExist) {
		return nil
	}
	if !errors.Is(err, syscall.ECONNREFUSED) && !errors.Is(err, syscall.ENOTSOCK) {
		return fmt.Errorf("cannot probe daemon socket %s: %w", socketPath, err)
	}
	if err := os.RemoveAll(socketPath); err != nil {
		return fmt.Errorf("failed to remove stale socket: %w", err)
	}
	log.Printf("Removed stale daemon socket %s", socketPath)
	return nil
}

func (s *Server) writePidFile() error {
	return os.WriteFile(s.cfg.PidFile, []byte(strconv.Itoa(os.Getpid())), 0644)
}

func Start(cfg *config.Config) error {
	// Guard before opening the database so a refused start never migrates
	// the schema under a live daemon.
	if err := cfg.EnsureDirs(); err != nil {
		return fmt.Errorf("failed to create directories: %w", err)
	}
	if err := claimSocket(cfg.SocketPath, cfg.PidFile); err != nil {
		return err
	}

	dbPath := cfg.GetDatabasePath("")
	database, err := db.Open(dbPath)
	if err != nil {
		return fmt.Errorf("failed to open database: %w", err)
	}

	server := NewServer(cfg, database)
	return server.Start()
}

func Stop(cfg *config.Config) error {
	conn, err := net.Dial("unix", cfg.SocketPath)
	if err != nil {
		return fmt.Errorf("daemon not running or cannot connect: %w", err)
	}
	defer func() { _ = conn.Close() }()

	msg, _ := NewMessage(MsgShutdown, nil)
	data, _ := EncodeMessage(msg)
	if _, err := conn.Write(data); err != nil {
		return fmt.Errorf("failed to send shutdown request: %w", err)
	}

	return nil
}

func Status(cfg *config.Config) (bool, int, error) {
	data, err := os.ReadFile(cfg.PidFile)
	if err != nil {
		if os.IsNotExist(err) {
			return false, 0, nil
		}
		return false, 0, err
	}

	// An unreadable PID or a process that cannot be signalled means the
	// daemon is not running, not that the status query failed.
	pid, err := strconv.Atoi(string(data))
	if err != nil {
		return false, 0, nil //nolint:nilerr // corrupt PID file
	}

	process, err := os.FindProcess(pid)
	if err != nil {
		return false, 0, nil //nolint:nilerr // no such process
	}

	err = process.Signal(syscall.Signal(0))
	if err != nil {
		_ = os.Remove(cfg.PidFile)
		return false, 0, nil //nolint:nilerr // stale PID file
	}

	return true, pid, nil
}
