# lau-git-agent

**THE repo-as-agent.** Git refs are the state machine. Git orphan branches are memory. Every decision is rewindable through provenance.

```rust
use lau_git_agent::*;

let mut repo = AgentRepo::init("/tmp/my-agent")?;   // git init + refs/agents/*
repo.bootstrap()?;                                   // generate identity, go idle

repo.inbox.post(InboxMessage { id: "t1".into(), from: "human".into(),
    timestamp: 0, intent: "build feature".into(), priority: 5 })?;

let tick = repo.tick()?;  // process inbox, transition state
```

## Git Refs as State Machine

```
refs/agents/
├── state        ← AgentState (Bootstrap → Idle → Executing → Error)
├── identity     ← SHA-256 fingerprint, version, parent commit
├── provenance   ← full decision diary with alternatives & tradeoffs
└── inbox        ← prioritized message queue
```

Every state transition is a git object. Every decision is documented. Everything rewinds.

## Provenance Enforcement

```rust
let mut prov = ProvenanceEntry::new("choose database", "gpt-4");
prov.add_alternative("postgres", "battle-tested", true);
prov.add_alternative("sqlite", "simpler", false);
prov.set_tradeoffs("postgres needs a server");
prov.set_debt("need migration scripts");

let sha = repo.commit_with_provenance(
    &["config.toml"],
    "feat: add postgres config",
    prov,
)?;
```

Provenance entries survive across commits. Query them by commit SHA, timestamp, or intent.

## Code Map Scanner

Zero-dependency codebase scanner (Rust, Python, JS/TS, Go, Shell):

```rust
let result = repo.scan_codebase()?;
println!("{} files, {} signatures", result.files_scanned, result.signatures.len());
// Output: "42 files, 187 signatures"
```

Extracts functions, classes, structs, traits, enums, interfaces — rendered as a searchable markdown index.

## Repo Layout

```
my-agent/
├── .git/
│   └── refs/agents/     ← state, identity, provenance, inbox
├── README.md
├── src/
│   └── agent.rs
└── docs/
    ├── gitagent1.md     ← Architecture: Core Model
    ├── gitagent2.md     ← Architecture: Git Refs
    ├── gitagent3.md     ← Architecture: Provenance
    ├── gitagent4.md     ← Architecture: Code Map
    └── gitagent5.md     ← Architecture: Agent Lifecycle
```

## Tests

**50 tests** — git ref CRUD, state persistence, provenance roundtrip (markdown ↔ struct), inbox priority, code map scanning, child spawning, full lifecycle integration.

## Ecosystem

- [lau-shell-kernel] — bare construct
- [lau-provider] — LLM provider abstraction
- [lau-tile-store] — SQLite-backed tile persistence
- **[lau-git-agent]** (this) — repo-as-agent
- [lau-git-render] — multi-format rendering

## License

MIT
