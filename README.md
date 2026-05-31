# lau-git-agent

A git-native agent. Git refs are the state machine, orphan branches are memory, commits are the communication bus. Every decision is rewindable through provenance.

## The concept in 60 seconds

Instead of a database, this agent uses git itself as its state store. Agent state lives in `refs/agents/state`. Identity in `refs/agents/identity`. Inbox in `refs/agents/inbox`. Provenance in `refs/agents/provenance`. Everything is content-addressed, versioned, and rewindable.

The agent is the repo. The repo is the agent. A 🦀 wearing a git tree as its shell.

## Quick start

```rust
use lau_git_agent::*;

// Initialize agent state in a repo
let repo = "/path/to/my/repo";
let state = AgentState::bootstrap();
state.save(repo)?;

// Later, load it back
let state = AgentState::load(repo)?;
assert_eq!(state.unwrap().mode, AgentMode::Bootstrap);

// Generate an identity
let identity = AgentIdentity::generate(repo)?;
identity.save(repo)?;
println!("Agent fingerprint: {}", identity.fingerprint());

// Write to the inbox
let inbox = AgentInbox::new(repo);
inbox.post(InboxMessage {
    id: "msg-1".into(),
    from: "human".into(),
    timestamp: now(),
    intent: "check build status".into(),
    priority: 5,
})?;

// Read the inbox
let messages = inbox.read_all()?;

// Document a decision with provenance
let mut entry = ProvenanceEntry::new("refactor auth module", "gpt-4");
entry.add_alternative("keep existing", "lower risk, higher debt", false);
entry.add_alternative("full rewrite", "clean slate, high effort", true);
entry.set_tradeoffs("Faster future development at the cost of a risky migration");
entry.set_debt("Need to add integration tests for new auth flow");
entry.link_commit("abc123");
entry.validate()?;

let mut ledger = ProvenanceLedger::new(repo);
ledger.add(entry)?;
println!("{}", ledger.render_full()); // markdown diary
```

## Key types

| Type | What it does |
|------|-------------|
| `GitRef` | Named reference in `refs/agents/` namespace — read/write JSON |
| `AgentState` | Bootstrap / Idle / Executing / AwaitingApproval / Error / Offline |
| `AgentIdentity` | Public key hash, creation time, parent SHA |
| `AgentInbox` | Priority-sorted message queue backed by git refs |
| `ProvenanceEntry` | Decision diary: intent, alternatives, tradeoffs, debt |
| `ProvenanceLedger` | Collection of provenance entries, queryable |
| `CodeMap` | Zero-dependency codebase scanner (regex-based) |
| `GitCommit` | Structured commit with provenance linkage |

## The refs/agents/ namespace

```
refs/agents/state       → AgentState (current mode, task, error)
refs/agents/identity    → AgentIdentity (public key, version, birth commit)
refs/agents/inbox       → Vec<InboxMessage> (priority queue)
refs/agents/provenance  → Vec<ProvenanceEntry> (decision diary)
refs/agents/memory/*    → Orphan branches for long-term memory
```

Every read/write is a git operation. Every state change is content-addressed. You can `git log` the agent's entire history.

## CodeMap — zero-dependency scanning

```rust
let map = CodeMap::new("/path/to/project");
let result = map.scan()?;
println!("{}", result.rendered);
// Lists all functions, structs, classes, interfaces across
// Rust, Python, JS/TS, Go, and shell scripts

let tokens = map.token_estimate(&result);
```

## Provenance as markdown

```rust
let entry = ProvenanceEntry::new("choose database", "claude-3");
entry.render_markdown(); // → full markdown document
// Can round-trip: ProvenanceEntry::from_markdown(md)
```

## Contributing

PRs welcome. This crate is part of the [SuperInstance](https://github.com/SuperInstance) ecosystem. The git-native agent model is core to the system — contributions to new ref types, provenance schema, or CodeMap language support are especially welcome.
