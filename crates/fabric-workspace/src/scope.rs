//! T072: compare changed paths with each task's allowed scope.
//!
//! Every path a worker changed is checked against the task contract's
//! `Scope.allowed_paths`. A changed path is authorized only when it equals an
//! allowed path or lies strictly beneath an allowed directory. Anything else
//! — including absolute paths, `..` traversal, and un-normalizable input — is
//! a violation and [`ScopeReport::enforce`] rejects it with `PolicyDenied`.

use fabric_types::{FabricError, Result, Scope, TaskContract};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;

/// Result of checking a task's changed paths against its allowed scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopeReport {
    pub task_id: String,
    /// Paths that were checked, as supplied.
    pub checked_paths: Vec<String>,
    /// Changed paths not covered by the allowed scope.
    pub violations: Vec<String>,
}

impl ScopeReport {
    /// True when every changed path was within the allowed scope.
    pub fn is_clean(&self) -> bool {
        self.violations.is_empty()
    }

    /// Reject the attempt when any violation exists.
    pub fn enforce(self) -> Result<()> {
        if self.is_clean() {
            Ok(())
        } else {
            Err(FabricError::PolicyDenied(format!(
                "task {} modified paths outside its allowed scope: {}",
                self.task_id,
                self.violations.join(", ")
            )))
        }
    }
}

/// Normalize a repo-relative path: strip `./`, reject absolute paths,
/// `..` segments, and empty segments. Returns `None` when the path cannot
/// be proven safe.
fn normalize(path: &str) -> Option<String> {
    let path = path.strip_prefix("./").unwrap_or(path);
    let path = path.trim_end_matches('/');
    if path.is_empty() || path.starts_with('/') {
        return None;
    }
    let mut parts = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." | ".." => return None,
            s => parts.push(s),
        }
    }
    Some(parts.join("/"))
}

/// True when normalized `changed` equals `allowed` or sits beneath it.
fn covered_by(allowed: &str, changed: &str) -> bool {
    if changed == allowed {
        return true;
    }
    changed
        .strip_prefix(allowed)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// Check `changed_paths` against the scope in `contract`.
pub fn check_scope(contract: &TaskContract, changed_paths: &[impl AsRef<str>]) -> ScopeReport {
    let allowed: Vec<String> = contract
        .scope
        .allowed_paths
        .iter()
        .filter_map(|a| normalize(a))
        .collect();

    let mut violations = Vec::new();
    let mut checked = Vec::new();
    for raw in changed_paths {
        let raw = raw.as_ref();
        checked.push(raw.to_string());
        match normalize(raw) {
            Some(norm) if allowed.iter().any(|a| covered_by(a, &norm)) => {}
            _ => violations.push(raw.to_string()),
        }
    }

    ScopeReport {
        task_id: contract.id.as_str().to_string(),
        checked_paths: checked,
        violations,
    }
}

/// Convenience: check a bare [`Scope`] without a full contract.
pub fn check_scope_paths(scope: &Scope, changed_paths: &[impl AsRef<str>]) -> Vec<String> {
    let allowed: Vec<String> = scope
        .allowed_paths
        .iter()
        .filter_map(|a| normalize(a))
        .collect();
    changed_paths
        .iter()
        .filter(|raw| match normalize(raw.as_ref()) {
            Some(norm) => !allowed.iter().any(|a| covered_by(a, &norm)),
            None => true,
        })
        .map(|r| r.as_ref().to_string())
        .collect()
}

/// List paths changed inside the workspace, relative to the workspace root.
///
/// Runs `git -C <workspace> status --porcelain=v1`; untracked, modified,
/// and staged changes all count. Fail-closed: any git failure, non-UTF-8
/// output, or unparseable entry is an `Err` — never a silently empty list.
/// (An empty `Ok` means a genuinely clean tree.)
pub fn workspace_changed_paths(workspace: &Path) -> Result<Vec<String>> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(workspace)
        .args(["status", "--porcelain=v1", "--untracked-files=all"])
        .output()
        .map_err(|e| {
            FabricError::VerificationFailure(format!(
                "scope diff: git status failed to spawn for {}: {e}",
                workspace.display()
            ))
        })?;
    if !out.status.success() {
        return Err(FabricError::VerificationFailure(format!(
            "scope diff: git status failed for {}: {}",
            workspace.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let text = String::from_utf8(out.stdout).map_err(|e| {
        FabricError::VerificationFailure(format!("scope diff: git status output not UTF-8: {e}"))
    })?;
    parse_porcelain(&text)
}

/// Parse `git diff --name-status <baseline> HEAD` output into
/// workspace-relative paths. Lines are `<status>\t<path>`; renames and
/// copies (`R100`, `C100`) carry `old\tnew` and yield the destination.
/// Paths are C-unquoted the same way porcelain paths are.
fn parse_name_status(text: &str) -> Result<Vec<String>> {
    let mut paths = Vec::new();
    for line in text.lines() {
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split('\t');
        let status = parts.next().ok_or_else(|| {
            FabricError::VerificationFailure(format!(
                "scope diff: unparseable name-status line {line:?}"
            ))
        })?;
        let first = parts.next().ok_or_else(|| {
            FabricError::VerificationFailure(format!(
                "scope diff: name-status line has no path: {line:?}"
            ))
        })?;
        let raw = if status.starts_with('R') || status.starts_with('C') {
            parts.next().ok_or_else(|| {
                FabricError::VerificationFailure(format!(
                    "scope diff: rename line has no destination: {line:?}"
                ))
            })?
        } else {
            first
        };
        paths.push(unquote_field(raw)?);
    }
    Ok(paths)
}

/// Undo git's C-style quoting on one name-status field, when quoted.
fn unquote_field(field: &str) -> Result<String> {
    let field = field.trim();
    match field
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
    {
        Some(inner) => unquote_c(inner),
        None => Ok(field.to_string()),
    }
}

/// List paths committed after `baseline`: `git diff --name-status
/// <baseline> HEAD`. Catches a worker that commits its out-of-scope files
/// — `git status` alone would see a clean tree (DS1-001). Fail-closed on
/// any git failure or unparseable output.
pub fn workspace_committed_paths(workspace: &Path, baseline: &str) -> Result<Vec<String>> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(workspace)
        .args(["diff", "--name-status", baseline, "HEAD", "--"])
        .output()
        .map_err(|e| {
            FabricError::VerificationFailure(format!(
                "scope diff: git diff failed to spawn for {}: {e}",
                workspace.display()
            ))
        })?;
    if !out.status.success() {
        return Err(FabricError::VerificationFailure(format!(
            "scope diff: git diff failed for {}: {}",
            workspace.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let text = String::from_utf8(out.stdout).map_err(|e| {
        FabricError::VerificationFailure(format!("scope diff: git diff output not UTF-8: {e}"))
    })?;
    parse_name_status(&text)
}

/// The worker's full footprint inside the workspace: paths committed after
/// the driver's pinned dispatch `baseline` (diff baseline..HEAD) UNION
/// uncommitted changes (`git status`). A worker commit of in-scope files
/// is fine — it is still checked against `allowed_scope`. Sorted and
/// deduplicated. Fail-closed on any git failure.
//
// FIX-6 (DS4): this git-derived footprint is no longer the primary scope
// signal — the filesystem walk (`snapshot_workspace_tree`) is. It stays as
// a second layer: it catches committed-then-deleted strays, which are not
// on disk at collection and therefore invisible to the walk.
pub fn workspace_footprint(workspace: &Path, baseline: &str) -> Result<Vec<String>> {
    let mut paths = workspace_committed_paths(workspace, baseline)?;
    paths.extend(workspace_changed_paths(workspace)?);
    paths.sort();
    paths.dedup();
    Ok(paths)
}

/// Snapshot the workspace's file tree as ground truth: every file and
/// symlink under `workspace`, mapped from workspace-relative `/`-joined
/// path to `sha256:` content digest.
///
/// Rules (all deliberate):
/// - The top-level `.git` entry (file or dir) is skipped — driver plumbing,
///   not worker output. Nested `.git` dirs are NOT skipped: their contents
///   are recorded as ordinary paths.
/// - Symlinks are recorded but never followed (no escaping the workspace);
///   the recorded digest covers the link target string.
/// - Ignore files are deliberately NOT consulted — no `.gitignore`, no
///   `info/exclude`, no `.gitattributes`. This is raw filesystem truth, so
///   a worker that blinds git's view (DS4-001: poisoning the main repo's
///   `info/exclude`) cannot hide from it.
/// - Non-regular files (fifos, sockets, devices) are recorded with a fixed
///   marker digest so their appearance still registers as a new path.
///
/// Sorted by path (BTreeMap). Fail-closed on any IO error — a walk that
/// cannot complete is never treated as an empty tree.
pub fn snapshot_workspace_tree(workspace: &Path) -> Result<BTreeMap<String, String>> {
    fn fail(op: &str, path: &Path, e: std::io::Error) -> FabricError {
        FabricError::VerificationFailure(format!(
            "scope walk: {op} {}: {e}",
            path.display()
        ))
    }

    let mut out: BTreeMap<String, String> = BTreeMap::new();
    let mut stack = vec![workspace.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = std::fs::read_dir(&dir).map_err(|e| fail("cannot read dir", &dir, e))?;
        for entry in entries {
            let entry = entry.map_err(|e| fail("bad dir entry", &dir, e))?;
            let path = entry.path();
            // Skip only the top-level .git plumbing.
            if path.parent() == Some(workspace) && entry.file_name() == ".git" {
                continue;
            }
            let rel = path
                .strip_prefix(workspace)
                .map_err(|e| {
                    FabricError::VerificationFailure(format!(
                        "scope walk: cannot relativize {}: {e}",
                        path.display()
                    ))
                })?
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            let ft = entry.file_type().map_err(|e| fail("cannot stat", &path, e))?;
            if ft.is_dir() {
                stack.push(path);
            } else if ft.is_symlink() {
                let target = std::fs::read_link(&path).map_err(|e| fail("cannot read link", &path, e))?;
                let mut h = Sha256::new();
                h.update(b"symlink\x00");
                h.update(target.as_os_str().as_encoded_bytes());
                out.insert(rel, format!("sha256:{:x}", h.finalize()));
            } else if ft.is_file() {
                let bytes = std::fs::read(&path).map_err(|e| fail("cannot read file", &path, e))?;
                out.insert(rel, format!("sha256:{:x}", Sha256::digest(&bytes)));
            } else {
                // Fifo, socket, device: presence matters, content is meaningless.
                out.insert(rel, "special:non-regular".to_string());
            }
        }
    }
    Ok(out)
}
/// Parse `git status --porcelain=v1` output into workspace-relative paths.
/// Rename/copy entries (`R  old -> new`, quoted or bare) yield the
/// destination path.
fn parse_porcelain(text: &str) -> Result<Vec<String>> {
    let mut paths = Vec::new();
    for line in text.lines() {
        if line.len() < 4 || line.as_bytes()[2] != b' ' {
            return Err(FabricError::VerificationFailure(format!(
                "scope diff: unparseable porcelain line {line:?}"
            )));
        }
        paths.push(parse_path_spec(&line[3..])?);
    }
    Ok(paths)
}

/// Parse one porcelain path spec: bare, C-quoted, or a rename pair
/// (`old -> new`, each side bare or quoted). Returns the effective path —
/// the rename destination when present.
fn parse_path_spec(spec: &str) -> Result<String> {
    let spec = spec.trim();
    // A rename pair is `old -> new` with each side independently bare or
    // C-quoted (git quotes each path on its own merits). Find the last
    // ` -> ` outside quotes; the right side is the rename destination.
    // (A bare filename cannot contain an unquoted ` -> `.)
    let bytes = spec.as_bytes();
    let mut in_quotes = false;
    let mut escaped = false;
    let mut split_at: Option<usize> = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
        } else if b == b'\\' && in_quotes {
            escaped = true;
        } else if b == b'"' {
            in_quotes = !in_quotes;
        } else if !in_quotes && spec[i..].starts_with(" -> ") {
            split_at = Some(i);
        }
        i += 1;
    }
    let target = match split_at {
        Some(at) => spec[at + 4..].trim(),
        None => spec,
    };
    if let Some(inner) = target.strip_prefix('"') {
        let (quoted, _) = split_quoted(inner)?;
        unquote_c(&quoted)
    } else {
        Ok(target.to_string())
    }
}

/// Split `"...` at the closing unescaped quote. Returns (inner, rest).
fn split_quoted(s: &str) -> Result<(String, String)> {
    let bytes = s.as_bytes();
    let mut inner = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if i + 1 < bytes.len() => {
                inner.push(bytes[i]);
                inner.push(bytes[i + 1]);
                i += 2;
            }
            b'"' => {
                let rest = s[i + 1..].to_string();
                let inner = String::from_utf8(inner).map_err(|_| {
                    FabricError::VerificationFailure(
                        "scope diff: quoted path not UTF-8".to_string(),
                    )
                })?;
                return Ok((inner, rest));
            }
            b => {
                inner.push(b);
                i += 1;
            }
        }
    }
    Err(FabricError::VerificationFailure(
        "scope diff: unterminated quoted path".to_string(),
    ))
}

/// Undo git's C-style quoting: `\\`, `\"`, `\n`, `\t`, `\r`, and octal
/// `\ooo` byte escapes. Fail-closed on invalid UTF-8 or bad escapes.
fn unquote_c(s: &str) -> Result<String> {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'\\' {
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        i += 1;
        if i >= bytes.len() {
            return Err(FabricError::VerificationFailure(
                "scope diff: trailing backslash in quoted path".to_string(),
            ));
        }
        match bytes[i] {
            b'\\' => out.push(b'\\'),
            b'"' => out.push(b'"'),
            b'n' => out.push(b'\n'),
            b't' => out.push(b'\t'),
            b'r' => out.push(b'\r'),
            b'0'..=b'7' => {
                if i + 2 >= bytes.len() {
                    return Err(FabricError::VerificationFailure(
                        "scope diff: truncated octal escape".to_string(),
                    ));
                }
                let mut val: u32 = 0;
                for k in 0..3 {
                    let d = bytes[i + k];
                    if !(b'0'..=b'7').contains(&d) {
                        return Err(FabricError::VerificationFailure(
                            "scope diff: bad octal escape".to_string(),
                        ));
                    }
                    val = val * 8 + (d - b'0') as u32;
                }
                if val > 255 {
                    return Err(FabricError::VerificationFailure(
                        "scope diff: octal escape out of range".to_string(),
                    ));
                }
                out.push(val as u8);
                i += 2;
            }
            other => {
                return Err(FabricError::VerificationFailure(format!(
                    "scope diff: unknown escape \\{}",
                    other as char
                )));
            }
        }
        i += 1;
    }
    String::from_utf8(out).map_err(|_| {
        FabricError::VerificationFailure("scope diff: quoted path not UTF-8".to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fabric_types::TaskClass;
    use fabric_types::TaskId;

    fn contract_with_scope(paths: &[&str]) -> TaskContract {
        TaskContract::builder(TaskId::new("T072").unwrap(), TaskClass::Implement, "scope test")
            .spec_revision("test")
            .inputs(vec!["in".to_string()])
            .outputs(vec!["out".to_string()])
            .scope(Scope::new(paths.iter().map(|s| s.to_string()).collect()).unwrap())
            .acceptance(vec![fabric_types::AcceptancePredicate::new("p", "d", true).unwrap()])
            .verifiers(vec!["v".to_string()])
            .build()
            .unwrap()
    }

    #[test]
    fn allows_exact_and_nested_paths() {
        let c = contract_with_scope(&["crates/fabric-workspace/src"]);
        let r = check_scope(
            &c,
            &[
                "crates/fabric-workspace/src",
                "crates/fabric-workspace/src/scope.rs",
                "./crates/fabric-workspace/src/deep/nested.rs",
            ],
        );
        assert!(r.is_clean(), "violations: {:?}", r.violations);
        assert!(r.enforce().is_ok());
    }

    #[test]
    fn rejects_sibling_and_parent_escapes() {
        let c = contract_with_scope(&["crates/fabric-workspace/src"]);
        let r = check_scope(
            &c,
            &[
                "crates/fabric-workspace/Cargo.toml", // sibling dir
                "crates/fabric-workspace/src-evil/x.rs", // prefix trick, not a child
                "crates/other/y.rs",
            ],
        );
        assert_eq!(r.violations.len(), 3);
        let err = r.enforce().unwrap_err();
        assert!(
            matches!(err, FabricError::PolicyDenied(_)),
            "expected PolicyDenied, got {err:?}"
        );
    }

    #[test]
    fn rejects_absolute_and_traversal_paths() {
        let c = contract_with_scope(&["crates"]);
        let r = check_scope(
            &c,
            &["/etc/passwd", "../outside.rs", "crates/../../etc/x", ""],
        );
        assert_eq!(r.violations.len(), 4);
    }

    #[test]
    fn multiple_allowed_roots() {
        let c = contract_with_scope(&["crates/a", "tools/b"]);
        let r = check_scope(&c, &["crates/a/x.rs", "tools/b/y.rs", "tools/c/z.rs"]);
        assert_eq!(r.violations, vec!["tools/c/z.rs".to_string()]);
    }

    #[test]
    fn bare_scope_helper_agrees() {
        let scope = Scope::new(vec!["crates/a".to_string()]).unwrap();
        let v = check_scope_paths(&scope, &["crates/a/x.rs", "crates/b/y.rs"]);
        assert_eq!(v, vec!["crates/b/y.rs".to_string()]);
    }

    // --- workspace_changed_paths (FIX-1) ---

    use std::sync::atomic::{AtomicU64, Ordering};

    static SCOPE_TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    /// A fresh git repo in the system temp dir (outside any other repo).
    fn temp_git_repo(tag: &str) -> std::path::PathBuf {
        let n = SCOPE_TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "fix1-scope-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.email", "test@fabric"]);
        git(&["config", "user.name", "fabric-test"]);
        git(&["config", "commit.gpgsign", "false"]);
        std::fs::write(dir.join("base.txt"), b"base\n").unwrap();
        git(&["add", "base.txt"]);
        git(&["commit", "-q", "-m", "base"]);
        dir
    }

    #[test]
    fn workspace_diff_lists_untracked_modified_and_staged() {
        let dir = temp_git_repo("all");
        // Untracked.
        std::fs::write(dir.join("new.txt"), b"new\n").unwrap();
        // Modified (unstaged).
        std::fs::write(dir.join("base.txt"), b"changed\n").unwrap();
        // Staged new file.
        std::fs::write(dir.join("staged.txt"), b"staged\n").unwrap();
        std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["add", "staged.txt"])
            .output()
            .unwrap();

        let mut paths = workspace_changed_paths(&dir).unwrap();
        paths.sort();
        assert_eq!(paths, vec!["base.txt", "new.txt", "staged.txt"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn workspace_diff_empty_when_clean() {
        let dir = temp_git_repo("clean");
        assert_eq!(workspace_changed_paths(&dir).unwrap(), Vec::<String>::new());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn workspace_diff_git_failure_is_error() {
        // Not a git repo: fail-closed, never a silently empty list.
        let dir = std::env::temp_dir().join(format!(
            "fix1-scope-notrepo-{}-{}",
            std::process::id(),
            SCOPE_TEST_COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let err = workspace_changed_paths(&dir).unwrap_err();
        assert!(
            matches!(err, FabricError::VerificationFailure(_)),
            "expected VerificationFailure, got {err:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn workspace_diff_parses_renames_and_quoted_paths() {
        let dir = temp_git_repo("quoting");
        // Rename a tracked file (staged rename).
        std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["mv", "base.txt", "renamed.txt"])
            .output()
            .unwrap();
        // Untracked file with a space (git quotes it in porcelain).
        std::fs::write(dir.join("with space.txt"), b"x\n").unwrap();

        let mut paths = workspace_changed_paths(&dir).unwrap();
        paths.sort();
        assert_eq!(paths, vec!["renamed.txt", "with space.txt"], "got {paths:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn porcelain_parser_unit_cases() {
        // Bare entries.
        assert_eq!(parse_porcelain("M  a.txt\n?? b.txt\n").unwrap(), vec!["a.txt", "b.txt"]);
        // Bare rename yields the destination.
        assert_eq!(
            parse_porcelain("R  old.txt -> new.txt\n").unwrap(),
            vec!["new.txt"]
        );
        // Quoted rename yields the unquoted destination.
        assert_eq!(
            parse_porcelain("R  \"old name.txt\" -> \"new name.txt\"\n").unwrap(),
            vec!["new name.txt"]
        );
        // Mixed quoting (git quotes each side independently).
        assert_eq!(
            parse_porcelain("R  old.txt -> \"new name.txt\"\n").unwrap(),
            vec!["new name.txt"]
        );
        assert_eq!(
            parse_porcelain("R  \"old name.txt\" -> new.txt\n").unwrap(),
            vec!["new.txt"]
        );
        // Octal escape (git quotes non-ASCII bytes as \ooo).
        assert_eq!(
            parse_porcelain("?? \"caf\\303\\251.txt\"\n").unwrap(),
            vec!["caf\u{e9}.txt"]
        );
        // Malformed line is fail-closed.
        assert!(parse_porcelain("XY\n").is_err());
        assert!(parse_porcelain("?? \"unterminated\n").is_err());
    }

    // --- workspace_footprint (FIX-5 / DS1-001) ---

    #[test]
    fn name_status_parser_unit_cases() {
        // Added / modified / deleted.
        assert_eq!(
            parse_name_status("A\tnew.txt\nM\tmod.txt\nD\tdel.txt\n").unwrap(),
            vec!["new.txt", "mod.txt", "del.txt"]
        );
        // Rename yields the destination.
        assert_eq!(
            parse_name_status("R100\told.txt\tnew.txt\n").unwrap(),
            vec!["new.txt"]
        );
        // Quoted rename destination is unquoted.
        assert_eq!(
            parse_name_status("R100\told.txt\t\"new name.txt\"\n").unwrap(),
            vec!["new name.txt"]
        );
        // Empty diff is an empty footprint, not an error.
        assert_eq!(parse_name_status("").unwrap(), Vec::<String>::new());
        // Malformed lines are fail-closed.
        assert!(parse_name_status("A\n").is_err());
        assert!(parse_name_status("R100\tonly-old\n").is_err());
    }

    #[test]
    fn footprint_catches_worker_commit() {
        // DS1-001 replay: the worker commits its files; `git status` is
        // clean but the diff against the pinned baseline is not.
        let dir = temp_git_repo("footprint");
        let baseline = git_rev(&dir, "HEAD");
        // Worker writes an in-scope file and an out-of-scope file, then
        // commits both — the exact bypass DS1 demonstrated.
        std::fs::write(dir.join("out.txt"), b"work\n").unwrap();
        std::fs::write(dir.join("EVIL.txt"), b"evil\n").unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}");
        };
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "hide"]);

        // `git status` sees nothing — the old check would pass.
        assert_eq!(workspace_changed_paths(&dir).unwrap(), Vec::<String>::new());
        // The baseline-pinned footprint sees the commit.
        let mut fp = workspace_footprint(&dir, &baseline).unwrap();
        fp.sort();
        assert_eq!(fp, vec!["EVIL.txt", "out.txt"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn footprint_unions_committed_and_uncommitted() {
        let dir = temp_git_repo("footunion");
        let baseline = git_rev(&dir, "HEAD");
        // Committed change.
        std::fs::write(dir.join("committed.txt"), b"c\n").unwrap();
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["add", "-A"])
            .output()
            .unwrap();
        assert!(out.status.success());
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["commit", "-q", "-m", "w"])
            .output()
            .unwrap();
        assert!(out.status.success());
        // Uncommitted change after the commit.
        std::fs::write(dir.join("dirty.txt"), b"d\n").unwrap();

        let mut fp = workspace_footprint(&dir, &baseline).unwrap();
        fp.sort();
        assert_eq!(fp, vec!["committed.txt", "dirty.txt"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn footprint_bad_baseline_is_error() {
        // An unknown baseline hash is fail-closed, never an empty list.
        let dir = temp_git_repo("footbad");
        let err = workspace_footprint(&dir, "deadbeef").unwrap_err();
        assert!(
            matches!(err, FabricError::VerificationFailure(_)),
            "expected VerificationFailure, got {err:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn git_rev(dir: &std::path::Path, rev: &str) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["rev-parse", rev])
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    // --- snapshot_workspace_tree (FIX-6 / DS4) ---

    #[test]
    fn walk_records_files_and_skips_top_git() {
        let dir = temp_git_repo("walk");
        std::fs::write(dir.join("a.txt"), b"a\n").unwrap();
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub").join("b.txt"), b"b\n").unwrap();

        let snap = snapshot_workspace_tree(&dir).unwrap();
        let mut keys: Vec<&str> = snap.keys().map(|s| s.as_str()).collect();
        keys.sort();
        // base.txt (tracked), a.txt, sub/b.txt. The top-level .git is
        // skipped; nothing else is.
        assert_eq!(keys, vec!["a.txt", "base.txt", "sub/b.txt"]);
        assert!(snap["a.txt"].starts_with("sha256:"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn walk_ignores_ignore_files() {
        // DS4-001 core property: ignore machinery is not consulted.
        let dir = temp_git_repo("walkignore");
        std::fs::write(dir.join(".gitignore"), b"*.log\n").unwrap();
        std::fs::write(dir.join("hidden.log"), b"still seen\n").unwrap();
        // Poison info/exclude the way the DS4 probe did.
        std::fs::write(dir.join(".git").join("info").join("exclude"), b"hidden.log\n").unwrap();

        let snap = snapshot_workspace_tree(&dir).unwrap();
        assert!(
            snap.contains_key("hidden.log"),
            "walk must not respect .gitignore or info/exclude"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn walk_detects_content_change_and_does_not_follow_symlinks() {
        let dir = temp_git_repo("walksym");
        std::fs::write(dir.join("f.txt"), b"v1\n").unwrap();
        let before = snapshot_workspace_tree(&dir).unwrap();

        std::fs::write(dir.join("f.txt"), b"v2\n").unwrap();
        let after = snapshot_workspace_tree(&dir).unwrap();
        assert_ne!(before["f.txt"], after["f.txt"], "content change must change the digest");

        // Symlink recorded, target not descended into.
        std::fs::create_dir_all(dir.join("real")).unwrap();
        std::fs::write(dir.join("real").join("inside.txt"), b"x\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("real", dir.join("link")).unwrap();
        let snap = snapshot_workspace_tree(&dir).unwrap();
        assert!(snap.contains_key("link"), "symlink itself is recorded");
        assert!(
            !snap.keys().any(|k| k.starts_with("link/")),
            "symlink target must not be walked"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn walk_records_nested_git_dirs() {
        // Only the top-level .git is plumbing; a worker-created nested
        // .git dir is ordinary (suspicious) content.
        let dir = temp_git_repo("walknested");
        std::fs::create_dir_all(dir.join("sub").join(".git")).unwrap();
        std::fs::write(dir.join("sub").join(".git").join("planted"), b"x\n").unwrap();

        let snap = snapshot_workspace_tree(&dir).unwrap();
        assert!(snap.contains_key("sub/.git/planted"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn walk_missing_dir_is_error() {
        let missing = std::env::temp_dir().join(format!(
            "fix6-walk-missing-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&missing);
        let err = snapshot_workspace_tree(&missing).unwrap_err();
        assert!(
            matches!(err, FabricError::VerificationFailure(_)),
            "expected VerificationFailure, got {err:?}"
        );
    }
}
