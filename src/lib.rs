//! `lau-git-agent` — A git-native agent.
//!
//! Git refs are the state machine. Git orphan branches are memory.
//! Git commits are the communication bus. Every decision is rewindable
//! through provenance.

use serde::{Deserialize, Serialize};
use serde::de::DeserializeOwned;
use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

// ---------------------------------------------------------------------------
// Error type
// ---------------------------------------------------------------------------

/// Errors that can occur during git agent operations.
#[derive(Debug, Clone)]
pub enum GitAgentError {
    /// The target directory is not a git repository.
    NotARepo(String),
    /// A git command failed.
    GitCommandFailed(String),
    /// A git reference was not found.
    RefNotFound(String),
    /// The agent state is invalid.
    InvalidState(String),
    /// Provenance data is missing.
    ProvenanceMissing(String),
    /// An I/O error occurred.
    IoError(String),
    /// A serialization/deserialization error occurred.
    SerializationError(String),
}

impl std::fmt::Display for GitAgentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GitAgentError::NotARepo(msg) => write!(f, "Not a repository: {}", msg),
            GitAgentError::GitCommandFailed(msg) => write!(f, "Git command failed: {}", msg),
            GitAgentError::RefNotFound(msg) => write!(f, "Reference not found: {}", msg),
            GitAgentError::InvalidState(msg) => write!(f, "Invalid state: {}", msg),
            GitAgentError::ProvenanceMissing(msg) => write!(f, "Provenance missing: {}", msg),
            GitAgentError::IoError(msg) => write!(f, "I/O error: {}", msg),
            GitAgentError::SerializationError(msg) => write!(f, "Serialization error: {}", msg),
        }
    }
}

impl std::error::Error for GitAgentError {}

impl From<std::io::Error> for GitAgentError {
    fn from(e: std::io::Error) -> Self {
        GitAgentError::IoError(e.to_string())
    }
}

impl From<serde_json::Error> for GitAgentError {
    fn from(e: serde_json::Error) -> Self {
        GitAgentError::SerializationError(e.to_string())
    }
}

// ---------------------------------------------------------------------------
// Helper: run a git command
// ---------------------------------------------------------------------------

fn git(repo_path: &str, args: &[&str]) -> Result<String, GitAgentError> {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo_path)
        .output()
        .map_err(|e| GitAgentError::GitCommandFailed(format!("Could not spawn git: {}", e)))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(GitAgentError::GitCommandFailed(stderr.trim().to_string()));
    }

    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn git_write_stdin(repo_path: &str, args: &[&str], stdin_content: &str) -> Result<String, GitAgentError> {
    let mut child = Command::new("git")
        .args(args)
        .current_dir(repo_path)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| GitAgentError::GitCommandFailed(format!("Could not spawn git: {}", e)))?;

    use std::io::Write;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(stdin_content.as_bytes()).map_err(|e| {
            GitAgentError::GitCommandFailed(format!("Failed to write to git stdin: {}", e))
        })?;
    }

    let output = child.wait_with_output().map_err(|e| {
        GitAgentError::GitCommandFailed(format!("Failed to wait for git: {}", e))
    })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(GitAgentError::GitCommandFailed(stderr.trim().to_string()));
    }

    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn random_hex(len: usize) -> String {
    use rand::Rng;
    let mut rng = rand::thread_rng();
    (0..len).map(|_| format!("{:x}", rng.gen_range(0..16))).collect()
}

// ---------------------------------------------------------------------------
// 1. GitRef — a named reference in the agent's namespace
// ---------------------------------------------------------------------------

/// A named git reference in the `refs/agents/` namespace.
pub struct GitRef {
    /// Short name, e.g. "state", "inbox", "identity"
    pub name: String,
    /// Full path, e.g. "refs/agents/state"
    pub full_path: String,
    /// Optional current SHA
    pub sha: Option<String>,
}

impl GitRef {
    /// Create a new GitRef. Automatically prefixes with `refs/agents/`.
    pub fn new(name: &str) -> Self {
        GitRef {
            name: name.to_string(),
            full_path: format!("refs/agents/{}", name),
            sha: None,
        }
    }

    /// Read the content of this reference via `git cat-file -p`.
    pub fn read(&self, repo_path: &str) -> Result<Option<String>, GitAgentError> {
        if !self.exists(repo_path) {
            return Ok(None);
        }
        let sha = git(repo_path, &["rev-parse", "--verify", &self.full_path])?;
        let content = git(repo_path, &["cat-file", "-p", &sha])?;
        Ok(Some(content))
    }

    /// Write content to this reference via hash-object + update-ref.
    pub fn write(&self, repo_path: &str, content: &str) -> Result<(), GitAgentError> {
        let sha = git_write_stdin(repo_path, &["hash-object", "-w", "--stdin"], content)?;
        git(repo_path, &["update-ref", &self.full_path, &sha])?;
        Ok(())
    }

    /// Write JSON-serializable data to this reference.
    pub fn write_json<T: Serialize>(&self, repo_path: &str, data: &T) -> Result<(), GitAgentError> {
        let json = serde_json::to_string_pretty(data)?;
        self.write(repo_path, &json)
    }

    /// Read and deserialize JSON from this reference.
    pub fn read_json<T: DeserializeOwned>(&self, repo_path: &str) -> Result<Option<T>, GitAgentError> {
        match self.read(repo_path)? {
            Some(content) => Ok(Some(serde_json::from_str(&content)?)),
            None => Ok(None),
        }
    }

    /// Delete this reference.
    pub fn delete(&self, repo_path: &str) -> Result<(), GitAgentError> {
        git(repo_path, &["update-ref", "-d", &self.full_path])?;
        Ok(())
    }

    /// Check if this reference exists.
    pub fn exists(&self, repo_path: &str) -> bool {
        git(repo_path, &["rev-parse", "--verify", "--quiet", &self.full_path]).is_ok()
    }

    /// Get the current SHA of this reference.
    pub fn get_sha(&self, repo_path: &str) -> Result<Option<String>, GitAgentError> {
        match git(repo_path, &["rev-parse", "--verify", &self.full_path]) {
            Ok(s) => Ok(Some(s)),
            Err(_) => Ok(None),
        }
    }
}

// ---------------------------------------------------------------------------
// 2. AgentState — the agent's current mode
// ---------------------------------------------------------------------------

/// The agent's operational mode.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum AgentMode {
    /// Initial bootstrapping phase.
    Bootstrap,
    /// Waiting for input.
    Idle,
    /// Actively executing a task.
    Executing,
    /// Waiting for human approval.
    AwaitingApproval,
    /// An error occurred.
    Error,
    /// Agent is offline.
    Offline,
}

/// The agent's current state, stored in `refs/agents/state`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentState {
    pub mode: AgentMode,
    pub task_id: Option<String>,
    pub context_hash: Option<String>,
    pub last_ping: u64,
    pub pending_tools: Vec<String>,
    pub error: Option<String>,
}

impl AgentState {
    pub fn idle() -> Self {
        AgentState {
            mode: AgentMode::Idle,
            task_id: None,
            context_hash: None,
            last_ping: now(),
            pending_tools: vec![],
            error: None,
        }
    }

    pub fn bootstrap() -> Self {
        AgentState {
            mode: AgentMode::Bootstrap,
            task_id: None,
            context_hash: None,
            last_ping: now(),
            pending_tools: vec![],
            error: None,
        }
    }

    pub fn executing(task: &str) -> Self {
        AgentState {
            mode: AgentMode::Executing,
            task_id: Some(task.to_string()),
            context_hash: None,
            last_ping: now(),
            pending_tools: vec![],
            error: None,
        }
    }

    pub fn error(msg: &str) -> Self {
        AgentState {
            mode: AgentMode::Error,
            task_id: None,
            context_hash: None,
            last_ping: now(),
            pending_tools: vec![],
            error: Some(msg.to_string()),
        }
    }

    pub fn is_idle(&self) -> bool {
        self.mode == AgentMode::Idle
    }

    pub fn is_executing(&self) -> bool {
        self.mode == AgentMode::Executing
    }

    /// Load state from `refs/agents/state`.
    pub fn load(repo_path: &str) -> Result<Option<Self>, GitAgentError> {
        let state_ref = GitRef::new("state");
        state_ref.read_json::<AgentState>(repo_path)
    }

    /// Save state to `refs/agents/state`.
    pub fn save(&self, repo_path: &str) -> Result<(), GitAgentError> {
        let state_ref = GitRef::new("state");
        state_ref.write_json(repo_path, self)
    }
}

// ---------------------------------------------------------------------------
// 3. AgentIdentity — the agent's identity
// ---------------------------------------------------------------------------

/// The agent's identity, stored in `refs/agents/identity`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentIdentity {
    pub public_key: String,
    pub created_at: u64,
    pub agent_version: String,
    /// SHA of the commit this agent was born from.
    pub parent_sha: Option<String>,
}

impl AgentIdentity {
    /// Generate a new identity.
    pub fn generate(repo_path: &str) -> Result<Self, GitAgentError> {
        use sha2::{Digest, Sha256};
        let seed = format!("lau-git-agent-{}-{}", now(), random_hex(16));
        let hash = Sha256::digest(seed.as_bytes());
        let public_key = format!("{:x}", hash);

        let parent_sha = git(repo_path, &["rev-parse", "HEAD"]).ok();

        Ok(AgentIdentity {
            public_key,
            created_at: now(),
            agent_version: env!("CARGO_PKG_VERSION").to_string(),
            parent_sha,
        })
    }

    /// Load identity from `refs/agents/identity`.
    pub fn load(repo_path: &str) -> Result<Option<Self>, GitAgentError> {
        let identity_ref = GitRef::new("identity");
        identity_ref.read_json::<AgentIdentity>(repo_path)
    }

    /// Save identity to `refs/agents/identity`.
    pub fn save(&self, repo_path: &str) -> Result<(), GitAgentError> {
        let identity_ref = GitRef::new("identity");
        identity_ref.write_json(repo_path, self)
    }

    /// Return the first 8 characters of the public key hash as a fingerprint.
    pub fn fingerprint(&self) -> String {
        self.public_key.chars().take(8).collect()
    }
}

// ---------------------------------------------------------------------------
// 4. ProvenanceEntry — a diary entry for a decision
// ---------------------------------------------------------------------------

/// An alternative considered during a decision.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Alternative {
    pub name: String,
    pub reason: String,
    pub selected: bool,
}

/// A provenance entry documenting a decision.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProvenanceEntry {
    pub id: String,
    pub timestamp: u64,
    pub commit_sha: Option<String>,
    pub intent: String,
    pub model_used: String,
    pub agent_host: String,
    pub alternatives: Vec<Alternative>,
    pub tradeoffs: String,
    pub debt: String,
}

impl ProvenanceEntry {
    pub fn new(intent: &str, model: &str) -> Self {
        ProvenanceEntry {
            id: format!("prov-{}", random_hex(12)),
            timestamp: now(),
            commit_sha: None,
            intent: intent.to_string(),
            model_used: model.to_string(),
            agent_host: "localhost".to_string(),
            alternatives: vec![],
            tradeoffs: String::new(),
            debt: String::new(),
        }
    }

    pub fn add_alternative(&mut self, name: &str, reason: &str, selected: bool) {
        self.alternatives.push(Alternative {
            name: name.to_string(),
            reason: reason.to_string(),
            selected,
        });
    }

    pub fn set_tradeoffs(&mut self, tradeoffs: &str) {
        self.tradeoffs = tradeoffs.to_string();
    }

    pub fn set_debt(&mut self, debt: &str) {
        self.debt = debt.to_string();
    }

    pub fn link_commit(&mut self, sha: &str) {
        self.commit_sha = Some(sha.to_string());
    }

    /// Render this provenance entry as a markdown file.
    pub fn render_markdown(&self) -> String {
        let _selected_alt = self
            .alternatives
            .iter()
            .find(|a| a.selected)
            .map(|a| a.name.as_str())
            .unwrap_or("none");

        let all_alts: String = self
            .alternatives
            .iter()
            .map(|a| {
                let marker = if a.selected { "✓" } else { " " };
                format!("- [{}] **{}**: {}", marker, a.name, a.reason)
            })
            .collect::<Vec<_>>()
            .join("\n");

        let sha_line = match &self.commit_sha {
            Some(s) => format!("- **Commit**: `{}`", s),
            None => "- **Commit**: _not yet committed_".to_string(),
        };

        format!(
            r#"# Provenance: {}

## Metadata
- **ID**: `{}`
- **Timestamp**: {}
- **Intent**: {}
- **Model**: {}
- **Agent**: {}
{}

## Alternatives Considered

{}

## Tradeoffs

{}

## Technical Debt Incurred

{}
"#,
            self.intent,
            self.id,
            self.timestamp,
            self.intent,
            self.model_used,
            self.agent_host,
            sha_line,
            if all_alts.is_empty() {
                "_none documented_".to_string()
            } else {
                all_alts
            },
            if self.tradeoffs.is_empty() {
                "_none documented_".to_string()
            } else {
                self.tradeoffs.clone()
            },
            if self.debt.is_empty() {
                "_none documented_".to_string()
            } else {
                self.debt.clone()
            },
        )
    }

    /// Validate required fields.
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errors = vec![];
        if self.id.is_empty() {
            errors.push("id is required".to_string());
        }
        if self.intent.is_empty() {
            errors.push("intent is required".to_string());
        }
        if self.model_used.is_empty() {
            errors.push("model_used is required".to_string());
        }
        if self.agent_host.is_empty() {
            errors.push("agent_host is required".to_string());
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// Parse a markdown string into a ProvenanceEntry.
    pub fn from_markdown(md: &str) -> Result<Self, GitAgentError> {
        let lines: Vec<&str> = md.lines().collect();
        let mut entry = ProvenanceEntry::new("unknown", "unknown");

        for (i, line) in lines.iter().enumerate() {
            let trimmed = line.trim();
            // Strip bullet prefix if present
            let stripped = trimmed.strip_prefix("- ").unwrap_or(trimmed);
            if stripped.starts_with("**ID**: `") {
                entry.id = stripped
                    .trim_start_matches("**ID**: `")
                    .trim_end_matches('`')
                    .trim()
                    .to_string();
            } else if stripped.starts_with("**Timestamp**: ") {
                let ts_str = stripped.trim_start_matches("**Timestamp**: ").trim();
                entry.timestamp = ts_str.parse().unwrap_or(0);
            } else if stripped.starts_with("**Intent**: ") {
                entry.intent = stripped.trim_start_matches("**Intent**: ").trim().to_string();
            } else if stripped.starts_with("**Model**: ") {
                entry.model_used = stripped.trim_start_matches("**Model**: ").trim().to_string();
            } else if stripped.starts_with("**Agent**: ") {
                entry.agent_host = stripped.trim_start_matches("**Agent**: ").trim().to_string();
            } else if stripped.starts_with("**Commit**: `") {
                let sha = stripped
                    .trim_start_matches("**Commit**: `")
                    .trim_end_matches('`')
                    .trim();
                if sha != "_not yet committed_" {
                    entry.commit_sha = Some(sha.to_string());
                }
            } else if let Some(alt_rest) = trimmed.strip_prefix("- [") {
                let selected = alt_rest.starts_with("x") || alt_rest.starts_with("✓");
                if let Some(after_bracket) = alt_rest.strip_prefix("x] ").or_else(|| alt_rest.strip_prefix("✓] ")).or_else(|| alt_rest.strip_prefix(" ] ")) {
                    if let Some(bold_start) = after_bracket.find("**") {
                        let after_first_bold = &after_bracket[bold_start + 2..];
                        if let Some(bold_end) = after_first_bold.find("**") {
                            let name = after_first_bold[..bold_end].trim();
                            let reason = after_first_bold[bold_end + 2..]
                                .trim()
                                .trim_start_matches(": ")
                                .trim_start_matches(':').trim();
                            entry.alternatives.push(Alternative {
                                name: name.to_string(),
                                reason: reason.to_string(),
                                selected,
                            });
                        }
                    }
                }
            } else if trimmed.starts_with("## Tradeoffs") {
                let mut t_lines = vec![];
                for l in &lines[i + 1..] {
                    let lt = l.trim();
                    if lt.starts_with("## ") || lt.starts_with("---") {
                        break;
                    }
                    if !lt.is_empty() && !lt.starts_with("_none") {
                        t_lines.push(lt.to_string());
                    }
                }
                entry.tradeoffs = t_lines.join("\n");
            } else if trimmed.starts_with("## Technical Debt Incurred") {
                let mut d_lines = vec![];
                for l in &lines[i + 1..] {
                    let lt = l.trim();
                    if lt.starts_with("## ") || lt.starts_with("---") {
                        break;
                    }
                    if !lt.is_empty() && !lt.starts_with("_none") {
                        d_lines.push(lt.to_string());
                    }
                }
                entry.debt = d_lines.join("\n");
            }
        }

        Ok(entry)
    }
}

// ---------------------------------------------------------------------------
// 5. ProvenanceLedger — the diary collection
// ---------------------------------------------------------------------------

/// A collection of provenance entries.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProvenanceLedger {
    pub entries: Vec<ProvenanceEntry>,
    #[serde(skip)]
    pub repo_path: String,
}

impl ProvenanceLedger {
    pub fn new(repo_path: &str) -> Self {
        ProvenanceLedger {
            entries: vec![],
            repo_path: repo_path.to_string(),
        }
    }

    pub fn add(&mut self, entry: ProvenanceEntry) -> Result<(), GitAgentError> {
        self.entries.push(entry);
        self.save()
    }

    pub fn latest(&self) -> Option<&ProvenanceEntry> {
        self.entries.last()
    }

    pub fn for_commit(&self, sha: &str) -> Option<&ProvenanceEntry> {
        self.entries.iter().find(|e| e.commit_sha.as_deref() == Some(sha))
    }

    pub fn since(&self, timestamp: u64) -> Vec<&ProvenanceEntry> {
        self.entries.iter().filter(|e| e.timestamp >= timestamp).collect()
    }

    /// Load the ledger from `refs/agents/provenance`.
    pub fn load(repo_path: &str) -> Result<Self, GitAgentError> {
        let prov_ref = GitRef::new("provenance");
        match prov_ref.read_json::<Vec<ProvenanceEntry>>(repo_path)? {
            Some(entries) => Ok(ProvenanceLedger {
                entries,
                repo_path: repo_path.to_string(),
            }),
            None => Ok(ProvenanceLedger {
                entries: vec![],
                repo_path: repo_path.to_string(),
            }),
        }
    }

    /// Save the ledger to `refs/agents/provenance`.
    pub fn save(&self) -> Result<(), GitAgentError> {
        let prov_ref = GitRef::new("provenance");
        prov_ref.write_json(&self.repo_path, &self.entries)
    }

    /// Render the full ledger as markdown.
    pub fn render_full(&self) -> String {
        if self.entries.is_empty() {
            return "# Provenance Ledger\n\n_(empty)_".to_string();
        }

        let entries_md: Vec<String> = self
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| {
                format!(
                    "## Entry {}\n\n{}",
                    i + 1,
                    e.render_markdown()
                        .lines()
                        .skip(1)
                        .collect::<Vec<_>>()
                        .join("\n")
                )
            })
            .collect();

        format!("# Provenance Ledger\n\nTotal entries: {}\n\n{}",
                self.entries.len(),
                entries_md.join("\n\n---\n\n"))
    }
}

// ---------------------------------------------------------------------------
// 6. CodeMap — zero-dependency codebase scanner
// ---------------------------------------------------------------------------

/// The kind of code signature found.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SigKind {
    Function,
    Class,
    Struct,
    Trait,
    Enum,
    Interface,
}

/// A code signature.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Signature {
    pub kind: SigKind,
    pub file: String,
    pub line: usize,
    pub name: String,
}

/// Result of a CodeMap scan.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeMapResult {
    pub files_scanned: usize,
    pub signatures: Vec<Signature>,
    pub rendered: String,
}

/// Zero-dependency codebase scanner using regex patterns.
#[derive(Debug, Clone)]
pub struct CodeMap {
    pub root: String,
    pub landmarks: HashMap<String, regex::Regex>,
}

impl CodeMap {
    pub fn new(root: &str) -> Self {
        let mut landmarks = HashMap::new();

        // Rust
        if let Ok(re) = regex::Regex::new(r"(?m)^\s*(pub\s+)?(async\s+)?fn\s+([a-zA-Z_][a-zA-Z0-9_]*)") {
            landmarks.insert("rust_fn".to_string(), re);
        }
        if let Ok(re) = regex::Regex::new(r"(?m)^\s*(pub\s+)?(struct|enum|trait|impl)\s+([a-zA-Z_][a-zA-Z0-9_]*)") {
            landmarks.insert("rust_type".to_string(), re);
        }

        // Python
        if let Ok(re) = regex::Regex::new(r"(?m)^\s*(async\s+)?def\s+([a-zA-Z_][a-zA-Z0-9_]*)") {
            landmarks.insert("py_fn".to_string(), re);
        }
        if let Ok(re) = regex::Regex::new(r"(?m)^\s*class\s+([a-zA-Z_][a-zA-Z0-9_]*)") {
            landmarks.insert("py_class".to_string(), re);
        }

        // JavaScript / TypeScript
        if let Ok(re) = regex::Regex::new(r"(?m)^\s*(export\s+)?(async\s+)?function\s+([a-zA-Z_$][a-zA-Z0-9_$]*)") {
            landmarks.insert("js_fn".to_string(), re);
        }
        if let Ok(re) = regex::Regex::new(r"(?m)^\s*(export\s+)?class\s+([a-zA-Z_$][a-zA-Z0-9_$]*)") {
            landmarks.insert("js_class".to_string(), re);
        }
        if let Ok(re) = regex::Regex::new(r"(?m)^\s*(export\s+)?interface\s+([a-zA-Z_$][a-zA-Z0-9_$]*)") {
            landmarks.insert("ts_interface".to_string(), re);
        }

        // Go
        if let Ok(re) = regex::Regex::new(r"(?m)^\s*func\s+([a-zA-Z_][a-zA-Z0-9_]*)") {
            landmarks.insert("go_fn".to_string(), re);
        }
        if let Ok(re) = regex::Regex::new(r"(?m)^\s*type\s+([a-zA-Z_][a-zA-Z0-9_]*)\s+(struct|interface)") {
            landmarks.insert("go_type".to_string(), re);
        }

        CodeMap { root: root.to_string(), landmarks }
    }

    /// Scan the codebase and extract signatures.
    pub fn scan(&self) -> Result<CodeMapResult, GitAgentError> {
        let mut signatures = vec![];
        let mut files_scanned = 0;

        let extensions = &["rs", "py", "js", "ts", "go", "sh"];
        let root_path = Path::new(&self.root);

        fn visit_dirs(
            dir: &Path,
            extensions: &[&str],
            landmarks: &HashMap<String, regex::Regex>,
            signatures: &mut Vec<Signature>,
            files_scanned: &mut usize,
        ) -> Result<(), GitAgentError> {
            if !dir.is_dir() {
                return Ok(());
            }
            let entries = std::fs::read_dir(dir)
                .map_err(|e| GitAgentError::IoError(e.to_string()))?;

            for entry in entries {
                let entry = entry.map_err(|e| GitAgentError::IoError(e.to_string()))?;
                let path = entry.path();

                if path.is_dir() {
                    let fname = path.file_name().unwrap_or_default().to_string_lossy();
                    if fname.starts_with('.') || fname == "node_modules" || fname == "target" {
                        continue;
                    }
                    visit_dirs(&path, extensions, landmarks, signatures, files_scanned)?;
                    continue;
                }

                let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
                if !extensions.contains(&ext) {
                    continue;
                }

                let content = std::fs::read_to_string(&path)
                    .map_err(|e| GitAgentError::IoError(e.to_string()))?;
                let rel_path = path.to_string_lossy().to_string();
                *files_scanned += 1;

                let sigs = CodeMap::scan_content(&rel_path, &content, landmarks);
                signatures.extend(sigs);
            }
            Ok(())
        }

        visit_dirs(root_path, extensions, &self.landmarks, &mut signatures, &mut files_scanned)?;

        let rendered = Self::render_result(&signatures, files_scanned);

        Ok(CodeMapResult { files_scanned, signatures, rendered })
    }

    /// Extract signatures from a single file.
    pub fn scan_file(&self, path: &str) -> Vec<Signature> {
        let content = match std::fs::read_to_string(path) {
            Ok(c) => c,
            Err(_) => return vec![],
        };
        Self::scan_content(path, &content, &self.landmarks)
    }

    fn scan_content(
        path: &str,
        content: &str,
        landmarks: &HashMap<String, regex::Regex>,
    ) -> Vec<Signature> {
        let mut signatures = vec![];

        for (key, re) in landmarks {
            for cap in re.captures_iter(content) {
                let line_num = content[..cap.get(0).unwrap().start()]
                    .lines()
                    .count()
                    + 1;

                let name = match key.as_str() {
                    "rust_fn" => cap.get(3),
                    "rust_type" => cap.get(3),
                    "py_fn" => cap.get(2),
                    "py_class" => cap.get(1),
                    "js_fn" => cap.get(3),
                    "js_class" => cap.get(2),
                    "ts_interface" => cap.get(2),
                    "go_fn" => cap.get(1),
                    "go_type" => cap.get(1),
                    _ => cap.get(1),
                };

                let name = name.map(|m| m.as_str().to_string()).unwrap_or_default();
                let kind = match key.as_str() {
                    "rust_fn" | "py_fn" | "js_fn" | "go_fn" => SigKind::Function,
                    "py_class" | "js_class" => SigKind::Class,
                    "rust_type" | "go_type" => {
                        let matched = cap.get(0).map(|m| m.as_str()).unwrap_or("");
                        if matched.contains("struct") { SigKind::Struct }
                        else if matched.contains("enum") { SigKind::Enum }
                        else if matched.contains("trait") { SigKind::Trait }
                        else { SigKind::Function }
                    },
                    "ts_interface" => SigKind::Interface,
                    _ => SigKind::Function,
                };

                signatures.push(Signature { kind, file: path.to_string(), line: line_num, name });
            }
        }
        signatures
    }

    fn render_result(signatures: &[Signature], files_scanned: usize) -> String {
        if signatures.is_empty() {
            return format!("# CodeMap\n\nFiles scanned: {}\nSignatures found: 0\n\n_(no signatures found)_",
                          files_scanned);
        }

        let mut by_file: HashMap<String, Vec<&Signature>> = HashMap::new();
        for sig in signatures {
            by_file.entry(sig.file.clone()).or_default().push(sig);
        }

        let mut output = format!("# CodeMap\n\nFiles scanned: {}\nSignatures found: {}\n\n",
                                 files_scanned, signatures.len());

        let mut files: Vec<_> = by_file.keys().collect();
        files.sort();

        for file in files {
            let sigs = &by_file[file];
            output.push_str(&format!("## `{}`\n\n", file));
            for sig in sigs {
                let kind_str = match sig.kind {
                    SigKind::Function => "fn",
                    SigKind::Class => "class",
                    SigKind::Struct => "struct",
                    SigKind::Trait => "trait",
                    SigKind::Enum => "enum",
                    SigKind::Interface => "interface",
                };
                output.push_str(&format!("- `{}` {}:{} -- {}\n", kind_str, sig.file, sig.line, sig.name));
            }
            output.push('\n');
        }
        output
    }

    /// Estimate tokens needed for the CodeMap result.
    pub fn token_estimate(&self, result: &CodeMapResult) -> usize {
        result.rendered.len() / 4 + result.signatures.len() * 2
    }
}

// ---------------------------------------------------------------------------
// 7. GitCommit — a structured commit with provenance
// ---------------------------------------------------------------------------

/// A structured git commit.
#[derive(Debug, Clone)]
pub struct GitCommit {
    pub sha: String,
    pub message: String,
    pub timestamp: u64,
    pub author: String,
    pub provenance_id: Option<String>,
    pub files_changed: Vec<String>,
    pub parent_shas: Vec<String>,
}

impl GitCommit {
    /// Parse a single line from `git log --format=...` output.
    pub fn parse_log_line(line: &str) -> Option<Self> {
        let parts: Vec<&str> = line.splitn(4, '|').collect();
        if parts.len() < 4 {
            return None;
        }

        Some(GitCommit {
            sha: parts[0].to_string(),
            timestamp: parts[1].parse().unwrap_or(0),
            author: parts[2].to_string(),
            message: parts[3].to_string(),
            provenance_id: None,
            files_changed: vec![],
            parent_shas: vec![],
        })
    }

    /// Get a diff summary for a repo.
    pub fn diff_summary(repo_path: &str) -> Result<String, GitAgentError> {
        git(repo_path, &["diff", "--stat"])
    }
}

// ---------------------------------------------------------------------------
// 8. AgentInbox — messages stored as git tree objects
// ---------------------------------------------------------------------------

/// A message in the agent's inbox.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboxMessage {
    pub id: String,
    pub from: String,
    pub timestamp: u64,
    pub intent: String,
    pub priority: u32,
}

/// The agent's inbox, backed by `refs/agents/inbox`.
#[derive(Debug, Clone)]
pub struct AgentInbox {
    pub repo_path: String,
    pub ref_name: String,
}

impl AgentInbox {
    pub fn new(repo_path: &str) -> Self {
        AgentInbox {
            repo_path: repo_path.to_string(),
            ref_name: "refs/agents/inbox".to_string(),
        }
    }

    /// Post a message to the inbox.
    pub fn post(&self, message: InboxMessage) -> Result<(), GitAgentError> {
        let inbox_ref = GitRef::new("inbox");
        let mut messages: Vec<InboxMessage> = inbox_ref.read_json(&self.repo_path)?.unwrap_or_default();
        messages.push(message);
        inbox_ref.write_json(&self.repo_path, &messages)
    }

    /// Read all messages from the inbox.
    pub fn read_all(&self) -> Result<Vec<InboxMessage>, GitAgentError> {
        let inbox_ref = GitRef::new("inbox");
        match inbox_ref.read_json(&self.repo_path)? {
            Some(msgs) => Ok(msgs),
            None => Ok(vec![]),
        }
    }

    /// Read the next message (first by priority, then by timestamp).
    pub fn read_next(&self) -> Result<Option<InboxMessage>, GitAgentError> {
        let inbox_ref = GitRef::new("inbox");
        let mut messages: Vec<InboxMessage> = match inbox_ref.read_json(&self.repo_path)? {
            Some(msgs) => msgs,
            None => return Ok(None),
        };

        if messages.is_empty() {
            return Ok(None);
        }

        messages.sort_by(|a, b| {
            b.priority.cmp(&a.priority).then(a.timestamp.cmp(&b.timestamp))
        });

        let next = messages.remove(0);
        inbox_ref.write_json(&self.repo_path, &messages)?;
        Ok(Some(next))
    }

    /// Count messages in the inbox.
    pub fn count(&self) -> Result<usize, GitAgentError> {
        let inbox_ref = GitRef::new("inbox");
        match inbox_ref.read_json::<Vec<InboxMessage>>(&self.repo_path)? {
            Some(msgs) => Ok(msgs.len()),
            None => Ok(0),
        }
    }

    /// Clear all messages from the inbox.
    pub fn clear(&self) -> Result<(), GitAgentError> {
        let inbox_ref = GitRef::new("inbox");
        inbox_ref.write_json(&self.repo_path, &Vec::<InboxMessage>::new())
    }
}

// ---------------------------------------------------------------------------
// 9. AgentRepo — THE top-level agent-as-repo interface
// ---------------------------------------------------------------------------

/// The agent's repo status summary.
#[derive(Debug, Clone)]
pub struct AgentRepoStatus {
    pub path: String,
    pub identity: Option<String>,
    pub mode: AgentMode,
    pub total_commits: u64,
    pub provenance_entries: usize,
    pub inbox_count: usize,
    pub code_map_files: usize,
}

/// What happened in one agent tick.
#[derive(Debug, Clone)]
pub struct AgentTickResult {
    pub state_before: AgentMode,
    pub state_after: AgentMode,
    pub messages_processed: usize,
    pub commits_made: usize,
    pub provenance_entries: usize,
    pub errors: Vec<String>,
}

/// The agent's state at a specific commit.
#[derive(Debug, Clone)]
pub struct AgentSnapshot {
    pub commit_sha: String,
    pub timestamp: u64,
    pub state: AgentState,
    pub provenance: Option<ProvenanceEntry>,
    pub files_changed: Vec<String>,
}

impl AgentSnapshot {
    pub fn summary(&self) -> String {
        let prov_info = match &self.provenance {
            Some(p) => format!("provenance: {}", p.intent),
            None => "no provenance".to_string(),
        };
        format!(
            "Snapshot at {} [{}]: mode={:?}, {}, {} files changed",
            &self.commit_sha[..8.min(self.commit_sha.len())],
            self.timestamp,
            self.state.mode,
            prov_info,
            self.files_changed.len()
        )
    }
}

/// THE top-level agent-as-repo interface.
#[derive(Debug)]
pub struct AgentRepo {
    pub path: String,
    pub state: AgentState,
    pub identity: Option<AgentIdentity>,
    pub ledger: ProvenanceLedger,
    pub inbox: AgentInbox,
    pub code_map: Option<CodeMap>,
}

impl AgentRepo {
    /// Initialize a new agent repo: git init + create refs/agents/* structure.
    pub fn init(path: &str) -> Result<Self, GitAgentError> {
        let p = Path::new(path);
        if !p.exists() {
            std::fs::create_dir_all(p)
                .map_err(|e| GitAgentError::IoError(e.to_string()))?;
        }

        git(path, &["init"])?;
        let _ = git(path, &["config", "user.name", "lau-git-agent"]);
        let _ = git(path, &["config", "user.email", "agent@lau.git"]);

        // Create README and initial commit
        let initial_content = b"# lau-git-agent\n\nA git-native agent.\n";
        std::fs::write(p.join("README.md"), initial_content)
            .map_err(|e| GitAgentError::IoError(e.to_string()))?;

        git(path, &["add", "README.md"])?;
        git(path, &["commit", "-m", "chore: initial commit"])?;

        // Create refs/agents/ namespace
        let state = AgentState::bootstrap();
        let identity = AgentIdentity::generate(path)?;

        state.save(path)?;
        identity.save(path)?;

        let ledger = ProvenanceLedger::new(path);
        ledger.save()?;

        let inbox = AgentInbox::new(path);
        inbox.clear()?;

        Ok(AgentRepo {
            path: path.to_string(),
            state: AgentState::bootstrap(),
            identity: Some(identity),
            ledger,
            inbox,
            code_map: None,
        })
    }

    /// Open an existing agent repo.
    pub fn open(path: &str) -> Result<Self, GitAgentError> {
        git(path, &["rev-parse", "--git-dir"])?;

        let state = AgentState::load(path)?.unwrap_or_else(AgentState::idle);
        let identity = AgentIdentity::load(path)?;
        let ledger = ProvenanceLedger::load(path)?;
        let inbox = AgentInbox::new(path);

        Ok(AgentRepo {
            path: path.to_string(),
            state,
            identity,
            ledger,
            inbox,
            code_map: None,
        })
    }

    /// Bootstrap: generate identity, set state to idle.
    pub fn bootstrap(&mut self) -> Result<(), GitAgentError> {
        if self.identity.is_none() {
            let identity = AgentIdentity::generate(&self.path)?;
            identity.save(&self.path)?;
            self.identity = Some(identity);
        }
        self.state = AgentState::idle();
        self.state.save(&self.path)
    }

    /// Get the current status.
    pub fn status(&self) -> AgentRepoStatus {
        let total_commits = git(&self.path, &["rev-list", "--count", "HEAD"])
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);

        let inbox_count = self.inbox.count().unwrap_or(0);
        let code_map_files = match &self.code_map {
            Some(cm) => cm.scan().map(|r| r.files_scanned).unwrap_or(0),
            None => 0,
        };

        AgentRepoStatus {
            path: self.path.clone(),
            identity: self.identity.as_ref().map(|i| i.fingerprint()),
            mode: self.state.mode.clone(),
            total_commits,
            provenance_entries: self.ledger.entries.len(),
            inbox_count,
            code_map_files,
        }
    }

    /// Commit with a provenance entry.
    pub fn commit_with_provenance(
        &mut self,
        files: &[&str],
        message: &str,
        mut prov: ProvenanceEntry,
    ) -> Result<String, GitAgentError> {
        for file in files {
            git(&self.path, &["add", file])?;
        }
        git(&self.path, &["commit", "-m", message])?;
        let sha = git(&self.path, &["rev-parse", "HEAD"])?;
        let sha_trimmed = sha.trim().to_string();
        prov.link_commit(&sha_trimmed);
        self.ledger.add(prov)?;
        Ok(sha_trimmed)
    }

    /// Load state at a specific commit (rewind).
    pub fn rewind_to(&self, sha: &str) -> Result<AgentSnapshot, GitAgentError> {
        let sha = sha.trim();
        // Verify the commit exists
        git(&self.path, &["cat-file", "-e", &format!("{}^{{commit}}", sha)])?;

        let log_output = git(
            &self.path,
            &["log", "-1", "--format=%H|%at|%an|%s", sha],
        )?;

        let commit = GitCommit::parse_log_line(&log_output)
            .ok_or_else(|| GitAgentError::InvalidState("Failed to parse commit".to_string()))?;

        let files_output = git(
            &self.path,
            &["diff-tree", "--no-commit-id", "-r", "--name-only", sha],
        )?;
        let files_changed: Vec<String> = files_output.lines().map(|l| l.to_string()).collect();
        let provenance = self.ledger.for_commit(sha).cloned();

        Ok(AgentSnapshot {
            commit_sha: commit.sha,
            timestamp: commit.timestamp,
            state: self.state.clone(),
            provenance,
            files_changed,
        })
    }

    /// Spawn a child agent repo.
    pub fn spawn_child(&self, target_path: &str) -> Result<AgentRepo, GitAgentError> {
        let mut child = AgentRepo::init(target_path)?;
        if let Some(identity) = &child.identity {
            let mut child_id = identity.clone();
            child_id.parent_sha = git(&self.path, &["rev-parse", "HEAD"]).ok();
            child_id.save(target_path)?;
            child.identity = Some(child_id);
        }
        Ok(child)
    }

    /// Scan the codebase.
    pub fn scan_codebase(&mut self) -> Result<CodeMapResult, GitAgentError> {
        let code_map = CodeMap::new(&self.path);
        let result = code_map.scan()?;
        self.code_map = Some(code_map);
        Ok(result)
    }

    /// One agent loop iteration.
    pub fn tick(&mut self) -> Result<AgentTickResult, GitAgentError> {
        let state_before = self.state.mode.clone();
        let errors = vec![];

        let messages = self.inbox.read_all().unwrap_or_default();
        let messages_processed = messages.len();

        if !messages.is_empty() {
            self.state = AgentState::executing("processing_inbox");
        } else if self.state.is_executing() {
            self.state = AgentState::idle();
        }

        self.state.last_ping = now();
        self.state.save(&self.path)?;

        Ok(AgentTickResult {
            state_before,
            state_after: self.state.mode.clone(),
            messages_processed,
            commits_made: 0,
            provenance_entries: self.ledger.entries.len(),
            errors,
        })
    }
}

// ---------------------------------------------------------------------------
// Test utilities
// ---------------------------------------------------------------------------

#[cfg(test)]
fn create_test_repo() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_string_lossy().to_string();

    Command::new("git")
        .args(&["init"])
        .current_dir(&path)
        .output()
        .unwrap();

    Command::new("git")
        .args(&["config", "user.name", "test"])
        .current_dir(&path)
        .output()
        .unwrap();
    Command::new("git")
        .args(&["config", "user.email", "test@test"])
        .current_dir(&path)
        .output()
        .unwrap();

    std::fs::write(Path::new(&path).join("README.md"), "# Test Repo").unwrap();
    Command::new("git")
        .args(&["add", "README.md"])
        .current_dir(&path)
        .output()
        .unwrap();
    Command::new("git")
        .args(&["commit", "-m", "initial commit"])
        .current_dir(&path)
        .output()
        .unwrap();

    (dir, path)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // ---- GitRef tests ----

    #[test]
    fn test_git_ref_new() {
        let r = GitRef::new("state");
        assert_eq!(r.name, "state");
        assert_eq!(r.full_path, "refs/agents/state");
        assert!(r.sha.is_none());
    }

    #[test]
    fn test_git_ref_write_and_read() {
        let (_dir, path) = create_test_repo();
        let r = GitRef::new("test_ref");
        r.write(&path, "hello world").unwrap();
        assert!(r.exists(&path));
        let sha = r.get_sha(&path).unwrap().unwrap();
        assert!(!sha.is_empty());
        let content = r.read(&path).unwrap().unwrap();
        assert_eq!(content, "hello world");
        r.delete(&path).unwrap();
        assert!(!r.exists(&path));
    }

    #[test]
    fn test_git_ref_json() {
        let (_dir, path) = create_test_repo();
        let r = GitRef::new("test_json");
        let data = vec!["a", "b", "c"];
        r.write_json(&path, &data).unwrap();
        let read_back: Vec<String> = r.read_json(&path).unwrap().unwrap();
        assert_eq!(read_back, vec!["a", "b", "c"]);
    }

    #[test]
    fn test_git_ref_not_exists() {
        let (_dir, path) = create_test_repo();
        let r = GitRef::new("nonexistent");
        assert!(!r.exists(&path));
        assert!(r.read(&path).unwrap().is_none());
    }

    // ---- AgentState tests ----

    #[test]
    fn test_agent_state_idle() {
        let s = AgentState::idle();
        assert_eq!(s.mode, AgentMode::Idle);
        assert!(s.is_idle());
        assert!(!s.is_executing());
    }

    #[test]
    fn test_agent_state_bootstrap() {
        let s = AgentState::bootstrap();
        assert_eq!(s.mode, AgentMode::Bootstrap);
    }

    #[test]
    fn test_agent_state_executing() {
        let s = AgentState::executing("test_task");
        assert_eq!(s.mode, AgentMode::Executing);
        assert!(s.is_executing());
        assert_eq!(s.task_id.unwrap(), "test_task");
    }

    #[test]
    fn test_agent_state_error() {
        let s = AgentState::error("something broke");
        assert_eq!(s.mode, AgentMode::Error);
        assert_eq!(s.error.unwrap(), "something broke");
    }

    #[test]
    fn test_agent_state_save_and_load() {
        let (_dir, path) = create_test_repo();
        let s = AgentState::executing("my_task");
        s.save(&path).unwrap();

        let loaded = AgentState::load(&path).unwrap().unwrap();
        assert_eq!(loaded.mode, AgentMode::Executing);
        assert_eq!(loaded.task_id.unwrap(), "my_task");
    }

    // ---- AgentIdentity tests ----

    #[test]
    fn test_identity_generate() {
        let (_dir, path) = create_test_repo();
        let id = AgentIdentity::generate(&path).unwrap();
        assert!(!id.public_key.is_empty());
        assert_eq!(id.agent_version, "0.1.0");
        assert_eq!(id.fingerprint().len(), 8);
    }

    #[test]
    fn test_identity_save_and_load() {
        let (_dir, path) = create_test_repo();
        let id = AgentIdentity::generate(&path).unwrap();
        id.save(&path).unwrap();

        let loaded = AgentIdentity::load(&path).unwrap().unwrap();
        assert_eq!(loaded.public_key, id.public_key);
        assert_eq!(loaded.fingerprint(), id.fingerprint());
    }

    // ---- ProvenanceEntry tests ----

    #[test]
    fn test_provenance_entry_new() {
        let p = ProvenanceEntry::new("decide on architecture", "gpt-4");
        assert!(p.id.starts_with("prov-"));
        assert_eq!(p.intent, "decide on architecture");
        assert_eq!(p.model_used, "gpt-4");
    }

    #[test]
    fn test_provenance_entry_alternatives() {
        let mut p = ProvenanceEntry::new("pick database", "claude-3");
        p.add_alternative("postgres", "battle-tested", true);
        p.add_alternative("sqlite", "simpler", false);

        assert_eq!(p.alternatives.len(), 2);
        assert!(p.alternatives[0].selected);
        assert!(!p.alternatives[1].selected);
    }

    #[test]
    fn test_provenance_entry_markdown_roundtrip() {
        let mut p = ProvenanceEntry::new("choose framework", "gpt-4");
        p.add_alternative("axum", "fast and ergonomic", true);
        p.add_alternative("actix", "battle-tested", false);
        p.set_tradeoffs("axum is newer but more ergonomic");
        p.set_debt("need to learn axum ecosystem");
        p.link_commit("abc123");

        let md = p.render_markdown();
        let parsed = ProvenanceEntry::from_markdown(&md).unwrap();

        assert_eq!(parsed.intent, p.intent);
        assert_eq!(parsed.model_used, p.model_used);
        assert_eq!(parsed.commit_sha, Some("abc123".to_string()));
        assert_eq!(parsed.alternatives.len(), 2);
        assert!(parsed.alternatives[0].selected);
        assert_eq!(parsed.alternatives[0].name, "axum");
    }

    #[test]
    fn test_provenance_entry_validate() {
        let p = ProvenanceEntry::new("test", "model");
        assert!(p.validate().is_ok());

        let empty = ProvenanceEntry {
            id: String::new(),
            intent: String::new(),
            model_used: String::new(),
            agent_host: String::new(),
            timestamp: 0,
            commit_sha: None,
            alternatives: vec![],
            tradeoffs: String::new(),
            debt: String::new(),
        };
        assert!(empty.validate().is_err());
    }

    // ---- ProvenanceLedger tests ----

    #[test]
    fn test_provenance_ledger_empty() {
        let (_dir, path) = create_test_repo();
        let ledger = ProvenanceLedger::load(&path).unwrap();
        assert!(ledger.entries.is_empty());
        assert!(ledger.latest().is_none());
    }

    #[test]
    fn test_provenance_ledger_add_and_save() {
        let (_dir, path) = create_test_repo();
        let mut ledger = ProvenanceLedger::new(&path);

        let p1 = ProvenanceEntry::new("decision 1", "model-a");
        ledger.add(p1).unwrap();

        assert_eq!(ledger.entries.len(), 1);

        // Reload
        let loaded = ProvenanceLedger::load(&path).unwrap();
        assert_eq!(loaded.entries.len(), 1);
        assert_eq!(loaded.latest().unwrap().intent, "decision 1");
    }

    #[test]
    fn test_provenance_ledger_since() {
        let (_dir, path) = create_test_repo();
        let mut ledger = ProvenanceLedger::new(&path);

        let p1 = ProvenanceEntry::new("old", "model");
        let ts = p1.timestamp;
        ledger.add(p1).unwrap();

        let p2 = ProvenanceEntry::new("new", "model");
        ledger.add(p2).unwrap();

        let recent = ledger.since(ts);
        assert_eq!(recent.len(), 2);

        let future = ledger.since(ts + 999_999_999);
        assert_eq!(future.len(), 0);
    }

    #[test]
    fn test_provenance_ledger_render_full() {
        let (_dir, path) = create_test_repo();
        let mut ledger = ProvenanceLedger::new(&path);

        let p = ProvenanceEntry::new("test render", "model-x");
        ledger.add(p).unwrap();

        let rendered = ledger.render_full();
        assert!(rendered.contains("Provenance Ledger"));
        assert!(rendered.contains("test render"));

        let empty_ledger = ProvenanceLedger::new(&path);
        assert!(empty_ledger.render_full().contains("(empty)"));
    }

    // ---- CodeMap tests ----

    #[test]
    fn test_codemap_new() {
        let cm = CodeMap::new("/tmp");
        assert!(!cm.landmarks.is_empty());
    }

    #[test]
    fn test_codemap_scan_file_rust() {
        let (_dir, path) = create_test_repo();
        let test_file = Path::new(&path).join("test.rs");
        std::fs::write(&test_file, "fn hello() {}\npub fn world() {}\nstruct Foo {}")
            .unwrap();

        let cm = CodeMap::new(&path);
        let sigs = cm.scan_file(test_file.to_str().unwrap());
        assert!(!sigs.is_empty());

        let has_fn = sigs.iter().any(|s| matches!(s.kind, SigKind::Function));
        let has_struct = sigs.iter().any(|s| matches!(s.kind, SigKind::Struct));
        assert!(has_fn);
        assert!(has_struct);
    }

    #[test]
    fn test_codemap_scan_file_python() {
        let (_dir, path) = create_test_repo();
        let test_file = Path::new(&path).join("test.py");
        std::fs::write(
            &test_file,
            "def hello():\n    pass\n\nclass MyClass:\n    pass\n",
        )
        .unwrap();

        let cm = CodeMap::new(&path);
        let sigs = cm.scan_file(test_file.to_str().unwrap());
        assert!(!sigs.is_empty());

        let has_fn = sigs.iter().any(|s| matches!(s.kind, SigKind::Function));
        let has_class = sigs.iter().any(|s| matches!(s.kind, SigKind::Class));
        assert!(has_fn);
        assert!(has_class);
    }

    #[test]
    fn test_codemap_scan_entire_repo() {
        let (_dir, path) = create_test_repo();

        std::fs::write(
            Path::new(&path).join("lib.rs"),
            "pub fn add(a: i32, b: i32) -> i32 { a + b }",
        )
        .unwrap();
        std::fs::write(Path::new(&path).join("utils.py"), "def util_func():\n    pass")
            .unwrap();

        let cm = CodeMap::new(&path);
        let result = cm.scan().unwrap();
        assert!(result.files_scanned >= 2);
        assert!(result.signatures.len() >= 2);
        assert!(!result.rendered.is_empty());
    }

    #[test]
    fn test_codemap_token_estimate() {
        let (_dir, path) = create_test_repo();
        let cm = CodeMap::new(&path);
        let result = cm.scan().unwrap();
        let estimate = cm.token_estimate(&result);
        assert!(estimate > 0);
    }

    #[test]
    fn test_codemap_rendered_output() {
        let (_dir, path) = create_test_repo();
        let cm = CodeMap::new(&path);
        let result = cm.scan().unwrap();
        assert!(result.rendered.starts_with("# CodeMap"));
    }

    // ---- GitCommit tests ----

    #[test]
    fn test_git_commit_parse_log_line() {
        let line = "abc123def456|1700000000|test_user|feat: implement feature";
        let commit = GitCommit::parse_log_line(line).unwrap();
        assert_eq!(commit.sha, "abc123def456");
        assert_eq!(commit.timestamp, 1700000000);
        assert_eq!(commit.author, "test_user");
        assert_eq!(commit.message, "feat: implement feature");
    }

    #[test]
    fn test_git_commit_parse_invalid_line() {
        let line = "not_enough_parts";
        assert!(GitCommit::parse_log_line(line).is_none());
    }

    #[test]
    fn test_git_commit_diff_summary() {
        let (_dir, path) = create_test_repo();
        let result = GitCommit::diff_summary(&path);
        // Should succeed but possibly empty if no uncommitted changes
        assert!(result.is_ok());
    }

    // ---- AgentInbox tests ----

    #[test]
    fn test_inbox_post_and_count() {
        let (_dir, path) = create_test_repo();
        let inbox = AgentInbox::new(&path);

        assert_eq!(inbox.count().unwrap(), 0);

        let msg = InboxMessage {
            id: "msg1".to_string(),
            from: "user".to_string(),
            timestamp: now(),
            intent: "say_hello".to_string(),
            priority: 1,
        };
        inbox.post(msg).unwrap();

        assert_eq!(inbox.count().unwrap(), 1);
    }

    #[test]
    fn test_inbox_read_all() {
        let (_dir, path) = create_test_repo();
        let inbox = AgentInbox::new(&path);

        let m1 = InboxMessage {
            id: "m1".to_string(),
            from: "alice".to_string(),
            timestamp: 100,
            intent: "greet".to_string(),
            priority: 1,
        };
        let m2 = InboxMessage {
            id: "m2".to_string(),
            from: "bob".to_string(),
            timestamp: 200,
            intent: "ask".to_string(),
            priority: 2,
        };
        inbox.post(m1).unwrap();
        inbox.post(m2).unwrap();

        let all = inbox.read_all().unwrap();
        assert_eq!(all.len(), 2);
    }

    #[test]
    fn test_inbox_read_next_priority() {
        let (_dir, path) = create_test_repo();
        let inbox = AgentInbox::new(&path);

        let low = InboxMessage {
            id: "low".to_string(),
            from: "user".to_string(),
            timestamp: 100,
            intent: "low_priority".to_string(),
            priority: 1,
        };
        let high = InboxMessage {
            id: "high".to_string(),
            from: "admin".to_string(),
            timestamp: 200,
            intent: "high_priority".to_string(),
            priority: 10,
        };
        inbox.post(low).unwrap();
        inbox.post(high).unwrap();

        let first = inbox.read_next().unwrap().unwrap();
        assert_eq!(first.id, "high");
        assert_eq!(inbox.count().unwrap(), 1);

        let second = inbox.read_next().unwrap().unwrap();
        assert_eq!(second.id, "low");
        assert_eq!(inbox.count().unwrap(), 0);

        assert!(inbox.read_next().unwrap().is_none());
    }

    #[test]
    fn test_inbox_read_next_empty() {
        let (_dir, path) = create_test_repo();
        let inbox = AgentInbox::new(&path);
        assert!(inbox.read_next().unwrap().is_none());
    }

    #[test]
    fn test_inbox_clear() {
        let (_dir, path) = create_test_repo();
        let inbox = AgentInbox::new(&path);

        inbox
            .post(InboxMessage {
                id: "test".to_string(),
                from: "user".to_string(),
                timestamp: now(),
                intent: "test".to_string(),
                priority: 0,
            })
            .unwrap();

        assert_eq!(inbox.count().unwrap(), 1);
        inbox.clear().unwrap();
        assert_eq!(inbox.count().unwrap(), 0);
    }

    // ---- AgentRepo tests ----

    #[test]
    fn test_agent_repo_init() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_string_lossy().to_string();

        let mut repo = AgentRepo::init(&path).unwrap();
        assert!(repo.identity.is_some());
        assert_eq!(repo.state.mode, AgentMode::Bootstrap);

        assert!(GitRef::new("state").exists(&path));
        assert!(GitRef::new("identity").exists(&path));
        assert!(GitRef::new("provenance").exists(&path));
        assert!(GitRef::new("inbox").exists(&path));
    }

    #[test]
    fn test_agent_repo_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_string_lossy().to_string();

        AgentRepo::init(&path).unwrap();
        let repo = AgentRepo::open(&path).unwrap();
        assert!(repo.identity.is_some());
    }

    #[test]
    fn test_agent_repo_bootstrap() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_string_lossy().to_string();

        let mut repo = AgentRepo::init(&path).unwrap();
        repo.bootstrap().unwrap();
        assert_eq!(repo.state.mode, AgentMode::Idle);
    }

    #[test]
    fn test_agent_repo_status() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_string_lossy().to_string();

        let repo = AgentRepo::init(&path).unwrap();
        let status = repo.status();
        assert_eq!(status.path, path);
        assert!(status.identity.is_some());
    }

    #[test]
    fn test_agent_repo_commit_with_provenance() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_string_lossy().to_string();

        let mut repo = AgentRepo::init(&path).unwrap();

        std::fs::write(Path::new(&path).join("hello.txt"), "Hello, Agent!").unwrap();

        let prov = ProvenanceEntry::new("create hello file", "test");
        let sha = repo
            .commit_with_provenance(&["hello.txt"], "feat: add hello file", prov)
            .unwrap();
        assert!(!sha.is_empty());

        assert_eq!(repo.ledger.entries.len(), 1);
        assert!(repo.ledger.latest().unwrap().commit_sha.is_some());
    }

    #[test]
    fn test_agent_repo_rewind_to() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_string_lossy().to_string();

        let repo = AgentRepo::init(&path).unwrap();

        // Make two commits
        std::fs::write(Path::new(&path).join("v1.txt"), "version 1").unwrap();
        git(&path, &["add", "v1.txt"]).unwrap();
        git(&path, &["commit", "-m", "v1"]).unwrap();
        let sha1 = git(&path, &["rev-parse", "HEAD"]).unwrap();

        std::fs::write(Path::new(&path).join("v2.txt"), "version 2").unwrap();
        git(&path, &["add", "v2.txt"]).unwrap();
        git(&path, &["commit", "-m", "v2"]).unwrap();

        let snapshot = repo.rewind_to(sha1.trim()).unwrap();
        assert!(!snapshot.files_changed.is_empty());
    }

    #[test]
    fn test_agent_repo_spawn_child() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_string_lossy().to_string();
        let child_path = format!("{}/child", path);

        let repo = AgentRepo::init(&path).unwrap();
        let child = repo.spawn_child(&child_path).unwrap();

        assert!(child.identity.is_some());
        assert!(child.identity.unwrap().parent_sha.is_some());
    }

    #[test]
    fn test_agent_repo_scan_codebase() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_string_lossy().to_string();

        let mut repo = AgentRepo::init(&path).unwrap();

        std::fs::write(
            Path::new(&path).join("src.rs"),
            "pub fn compute(x: i32) -> i32 { x * 2 }",
        )
        .unwrap();

        let result = repo.scan_codebase().unwrap();
        assert!(result.files_scanned > 0);
        assert!(!result.signatures.is_empty());
    }

    #[test]
    fn test_agent_repo_tick_idle() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_string_lossy().to_string();

        let mut repo = AgentRepo::init(&path).unwrap();
        repo.bootstrap().unwrap();

        let result = repo.tick().unwrap();
        assert_eq!(result.state_before, AgentMode::Idle);
        assert_eq!(result.state_after, AgentMode::Idle);
    }

    #[test]
    fn test_agent_repo_tick_with_messages() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_string_lossy().to_string();

        let mut repo = AgentRepo::init(&path).unwrap();
        repo.bootstrap().unwrap();

        // Post a message
        repo.inbox
            .post(InboxMessage {
                id: "test".to_string(),
                from: "user".to_string(),
                timestamp: now(),
                intent: "process_me".to_string(),
                priority: 5,
            })
            .unwrap();

        let result = repo.tick().unwrap();
        assert_eq!(result.state_before, AgentMode::Idle);
        assert_eq!(result.state_after, AgentMode::Executing);
        assert_eq!(result.messages_processed, 1);
    }

    // ---- AgentSnapshot tests ----

    #[test]
    fn test_agent_snapshot_summary() {
        let snapshot = AgentSnapshot {
            commit_sha: "abcdef1234567890".to_string(),
            timestamp: 1700000000,
            state: AgentState::idle(),
            provenance: None,
            files_changed: vec!["file1.rs".to_string()],
        };
        let summary = snapshot.summary();
        assert!(summary.contains("abcdef12"));
        assert!(summary.contains("Idle"));
    }

    #[test]
    fn test_agent_snapshot_summary_with_provenance() {
        let prov = ProvenanceEntry::new("added feature", "gpt-4");
        let snapshot = AgentSnapshot {
            commit_sha: "deadbeef".to_string(),
            timestamp: 1700000001,
            state: AgentState::executing("feat"),
            provenance: Some(prov),
            files_changed: vec![],
        };
        let summary = snapshot.summary();
        assert!(summary.contains("deadbeef"));
        assert!(summary.contains("Executing"));
    }

    // ---- AgentRepoStatus ----

    #[test]
    fn test_agent_repo_status_contains_identity() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_string_lossy().to_string();

        let repo = AgentRepo::init(&path).unwrap();
        let status = repo.status();
        assert!(status.identity.is_some());
        assert_eq!(status.identity.unwrap().len(), 8);
    }

    // ---- Integration tests ----

    #[test]
    fn test_integration_full_workflow() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_string_lossy().to_string();

        // Init
        let mut repo = AgentRepo::init(&path).unwrap();
        assert_eq!(repo.state.mode, AgentMode::Bootstrap);

        // Bootstrap
        repo.bootstrap().unwrap();
        assert_eq!(repo.state.mode, AgentMode::Idle);

        // Post a message
        repo.inbox
            .post(InboxMessage {
                id: "task-1".to_string(),
                from: "human".to_string(),
                timestamp: now(),
                intent: "add code".to_string(),
                priority: 10,
            })
            .unwrap();

        // Tick to process
        let tick = repo.tick().unwrap();
        assert_eq!(tick.messages_processed, 1);

        // Create a file and commit with provenance
        std::fs::write(Path::new(&path).join("agent.rs"), "pub fn think() -> bool { true }")
            .unwrap();

        let prov = ProvenanceEntry::new("implement think function", "gpt-4");
        repo.commit_with_provenance(&["agent.rs"], "feat: add think function", prov)
            .unwrap();

        // Scan codebase
        let scan = repo.scan_codebase().unwrap();
        assert!(scan.signatures.len() >= 1);

        // Verify refs
        assert!(GitRef::new("state").exists(&path));
        assert!(GitRef::new("identity").exists(&path));

        // Spawn child
        let child_path = format!("{}/child", path);
        let child = repo.spawn_child(&child_path).unwrap();
        assert!(child.identity.is_some());

        // Open and verify child
        let opened = AgentRepo::open(&child_path).unwrap();
        assert!(opened.identity.is_some());
    }

    #[test]
    fn test_integration_inbox_clear_and_reuse() {
        let (_dir, path) = create_test_repo();

        let inbox = AgentInbox::new(&path);

        // Start empty
        assert_eq!(inbox.count().unwrap(), 0);

        // Post and read
        inbox
            .post(InboxMessage {
                id: "a".to_string(),
                from: "u1".to_string(),
                timestamp: 1,
                intent: "msg_a".to_string(),
                priority: 1,
            })
            .unwrap();

        inbox
            .post(InboxMessage {
                id: "b".to_string(),
                from: "u2".to_string(),
                timestamp: 2,
                intent: "msg_b".to_string(),
                priority: 5,
            })
            .unwrap();

        // Read next (highest priority first)
        let next = inbox.read_next().unwrap().unwrap();
        assert_eq!(next.id, "b");

        // Clear remaining
        inbox.clear().unwrap();
        assert_eq!(inbox.count().unwrap(), 0);
    }

    #[test]
    fn test_integration_agent_state_persistence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_string_lossy().to_string();

        AgentRepo::init(&path).unwrap();

        // Write a custom state
        let custom = AgentState::error("test error");
        custom.save(&path).unwrap();

        // Load it back via AgentRepo
        let repo = AgentRepo::open(&path).unwrap();
        assert_eq!(repo.state.mode, AgentMode::Error);
        assert_eq!(repo.state.error.unwrap(), "test error");
    }

    #[test]
    fn test_codemap_scan_js_ts_go() {
        let (_dir, path) = create_test_repo();
        let cm = CodeMap::new(&path);

        std::fs::write(Path::new(&path).join("app.js"), "function hello() {}\nclass App {}")
            .unwrap();
        std::fs::write(
            Path::new(&path).join("types.ts"),
            "export interface User { name: string }",
        )
        .unwrap();
        std::fs::write(Path::new(&path).join("server.go"), "func main() {}\ntype Config struct {}")
            .unwrap();

        let result = cm.scan().unwrap();
        assert!(result.signatures.len() >= 4);

        let has_js_fn = result.signatures.iter().any(|s| s.name == "hello");
        let has_go_fn = result.signatures.iter().any(|s| s.name == "main");
        assert!(has_js_fn);
        assert!(has_go_fn);
    }
}
