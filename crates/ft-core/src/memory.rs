//! Real memory measurement for the toolbar RAM pill: the
//! proportional set size (PSS) of this process and every
//! descendant (CEF renderer/GPU/utility processes are children
//! of the shell), read from `/proc/<pid>/smaps_rollup`.
//!
//! Why PSS, not RSS: Chromium processes share many pages
//! (libraries, shared memory). Summing RSS counted each shared
//! page once per process — one Google tab read 2.2 GB on a real
//! machine. PSS apportions shared pages between the processes
//! sharing them, so the sum is the honest physical footprint.
//! When `smaps_rollup` is unreadable for a process (old kernel,
//! permissions), that process falls back to its RSS.

use std::collections::{HashMap, HashSet};

/// Parse the parent pid from `/proc/<pid>/stat` contents. The
/// comm field is parenthesised and may itself contain spaces
/// and parentheses, so fields are read after the *last* `)`.
pub fn parse_stat_ppid(stat: &str) -> Option<u32> {
    let after_comm = stat.rsplit_once(')')?.1;
    // Fields after comm: state, ppid, pgrp, ...
    let mut fields = after_comm.split_whitespace();
    let _state = fields.next()?;
    fields.next()?.parse().ok()
}

/// Parse `VmRSS:` (resident set size) from `/proc/<pid>/status`
/// contents, in bytes. Kernel threads and zombies have no
/// VmRSS line; they contribute 0.
pub fn parse_status_rss_bytes(status: &str) -> Option<u64> {
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
            return kb.checked_mul(1024);
        }
    }
    None
}

/// Parse `Pss:` from `/proc/<pid>/smaps_rollup` contents, in
/// bytes. Note the exact prefix: `Pss_Anon:`/`Pss_File:` lines
/// must not match.
pub fn parse_smaps_pss_bytes(smaps: &str) -> Option<u64> {
    for line in smaps.lines() {
        if let Some(rest) = line.strip_prefix("Pss:") {
            let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
            return kb.checked_mul(1024);
        }
    }
    None
}

/// Sum memory over a process tree given (pid, ppid, rss_bytes)
/// rows. Pure, so the tree walk is testable without `/proc`.
/// Rows for processes that vanished mid-scan are simply absent;
/// a pid appearing twice is counted once.
pub fn tree_memory_bytes(rows: &[(u32, u32, u64)], root_pid: u32) -> u64 {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut rss: HashMap<u32, u64> = HashMap::new();
    for &(pid, ppid, bytes) in rows {
        children.entry(ppid).or_default().push(pid);
        rss.insert(pid, bytes);
    }
    let mut total = 0u64;
    let mut seen: HashSet<u32> = HashSet::new();
    let mut stack = vec![root_pid];
    while let Some(pid) = stack.pop() {
        if !seen.insert(pid) {
            continue;
        }
        total = total.saturating_add(rss.get(&pid).copied().unwrap_or(0));
        if let Some(kids) = children.get(&pid) {
            stack.extend(kids.iter().copied());
        }
    }
    total
}

/// One process in the tree, for the diagnostics page: which
/// Chromium role it is and its PSS. The pill total is the sum
/// of these rows — diagnostics exists so a "1.2 GB, 2 tabs"
/// report can say *which* processes hold it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessMemory {
    pub pid: u32,
    /// `browser (shell)`, `renderer`, `gpu`, `utility: network`,
    /// `zygote`, … from the CEF `--type=` argument.
    pub role: String,
    pub bytes: u64,
}

/// Role label from a NUL-separated `/proc/<pid>/cmdline`.
/// Pure, so the labelling is testable without `/proc`.
pub fn process_role(cmdline: &[u8], is_root: bool) -> String {
    if is_root {
        return "browser (shell)".to_owned();
    }
    let text = String::from_utf8_lossy(cmdline);
    let mut role = "child".to_owned();
    for arg in text.split('\0') {
        if let Some(kind) = arg.strip_prefix("--type=") {
            role = kind.to_owned();
        }
        if let Some(sub) = arg.strip_prefix("--utility-sub-type=") {
            let short = sub.rsplit('.').next().unwrap_or(sub);
            role = format!("utility: {}", short.to_ascii_lowercase());
        }
    }
    role
}

/// Scan `/proc` once: (pid, ppid, bytes, role) for every
/// readable process. `None` when `/proc` is unavailable.
fn scan_processes(root_pid: u32) -> Option<Vec<(u32, u32, u64, String)>> {
    let mut rows = Vec::new();
    let mut root_seen = false;
    for entry in std::fs::read_dir("/proc").ok()? {
        let Ok(entry) = entry else {
            continue;
        };
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        let base = entry.path();
        let Ok(stat) = std::fs::read_to_string(base.join("stat")) else {
            continue; // vanished mid-scan
        };
        let Some(ppid) = parse_stat_ppid(&stat) else {
            continue;
        };
        let bytes = std::fs::read_to_string(base.join("smaps_rollup"))
            .ok()
            .and_then(|smaps| parse_smaps_pss_bytes(&smaps))
            .or_else(|| {
                std::fs::read_to_string(base.join("status"))
                    .ok()
                    .and_then(|status| parse_status_rss_bytes(&status))
            })
            .unwrap_or(0);
        if pid == root_pid {
            root_seen = true;
        }
        let cmdline = std::fs::read(base.join("cmdline")).unwrap_or_default();
        let role = process_role(&cmdline, pid == root_pid);
        rows.push((pid, ppid, bytes, role));
    }
    root_seen.then_some(rows)
}

/// PSS of `root_pid` and all its descendants, from `/proc`
/// (per-process RSS fallback when `smaps_rollup` is
/// unreadable). `None` when `/proc` is unavailable (non-Linux)
/// or the root process itself cannot be read — the pill then
/// shows only the asleep count rather than a made-up number.
/// Includes the shell itself and every CEF child (GPU,
/// renderer, utility, zygote): nothing is double-counted
/// because PSS apportions shared pages.
pub fn process_tree_memory_bytes(root_pid: u32) -> Option<u64> {
    let rows = scan_processes(root_pid)?;
    let triples: Vec<(u32, u32, u64)> = rows
        .iter()
        .map(|&(pid, ppid, bytes, _)| (pid, ppid, bytes))
        .collect();
    Some(tree_memory_bytes(&triples, root_pid))
}

/// Per-process PSS breakdown of the tree, largest first, for
/// the diagnostics page. Sums to
/// [`process_tree_memory_bytes`] (same scan, same tree walk).
pub fn process_tree_breakdown(root_pid: u32) -> Option<Vec<ProcessMemory>> {
    let rows = scan_processes(root_pid)?;
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut by_pid: HashMap<u32, (u64, String)> = HashMap::new();
    for (pid, ppid, bytes, role) in rows {
        children.entry(ppid).or_default().push(pid);
        by_pid.insert(pid, (bytes, role));
    }
    let mut out = Vec::new();
    let mut seen: HashSet<u32> = HashSet::new();
    let mut stack = vec![root_pid];
    while let Some(pid) = stack.pop() {
        if !seen.insert(pid) {
            continue;
        }
        if let Some((bytes, role)) = by_pid.get(&pid) {
            out.push(ProcessMemory {
                pid,
                role: role.clone(),
                bytes: *bytes,
            });
        }
        if let Some(kids) = children.get(&pid) {
            stack.extend(kids.iter().copied());
        }
    }
    out.sort_by_key(|row| std::cmp::Reverse(row.bytes));
    Some(out)
}

/// Pill label for a byte count: whole MB under a gigabyte,
/// one decimal above it (`412 MB`, `1.2 GB`). Binary units,
/// matching how the OS reports memory.
pub fn format_memory(bytes: u64) -> String {
    const MB: u64 = 1024 * 1024;
    const GB: u64 = 1024 * MB;
    if bytes >= GB {
        format!("{:.1} GB", bytes as f64 / GB as f64)
    } else {
        format!("{} MB", bytes / MB)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_ppid_survives_spaces_and_parens_in_comm() {
        // comm = "feathertab (renderer)" — naive splitting
        // would read the wrong field as ppid.
        let stat = "4242 (feathertab (renderer)) S 1000 4242 1000 0 -1 4194304";
        assert_eq!(parse_stat_ppid(stat), Some(1000));
        assert_eq!(parse_stat_ppid("1 (init) S 0 1 1"), Some(0));
        assert_eq!(parse_stat_ppid("garbage"), None);
        assert_eq!(parse_stat_ppid(""), None);
    }

    #[test]
    fn status_rss_parses_kibibytes() {
        let status = "Name:\tfeathertab\nVmPeak:\t 900000 kB\nVmRSS:\t  123456 kB\nThreads:\t9\n";
        assert_eq!(parse_status_rss_bytes(status), Some(123456 * 1024));
        // Kernel thread / zombie: no VmRSS line.
        assert_eq!(parse_status_rss_bytes("Name:\tkthreadd\n"), None);
        assert_eq!(parse_status_rss_bytes("VmRSS:\n"), None);
        assert_eq!(
            parse_status_rss_bytes("VmRSS:\t18446744073709551615 kB\n"),
            None
        );
    }

    #[test]
    fn tree_sum_includes_descendants_only() {
        // root 10 -> children 11, 12 -> grandchild 13.
        // 99 is unrelated; 14's parent is gone (reparented rows
        // simply are not reached from the root).
        let rows = [
            (10, 1, 100),
            (11, 10, 200),
            (12, 10, 300),
            (13, 11, 400),
            (99, 1, 10_000),
            (14, 77, 10_000),
        ];
        assert_eq!(tree_memory_bytes(&rows, 10), 1000);
        assert_eq!(tree_memory_bytes(&rows, 99), 10_000);
        assert_eq!(tree_memory_bytes(&rows, 12345), 0);
        // Duplicate row for one pid counts once.
        let dup = [(10, 1, 100), (10, 1, 100), (11, 10, 50)];
        assert_eq!(tree_memory_bytes(&dup, 10), 150);
    }

    #[test]
    fn process_role_labels_cef_children() {
        assert_eq!(process_role(b"feathertab\0", true), "browser (shell)");
        assert_eq!(
            process_role(b"feathertab\0--type=renderer\0--lang=en\0", false),
            "renderer"
        );
        assert_eq!(
            process_role(
                b"exe\0--type=utility\0--utility-sub-type=network.mojom.NetworkService\0",
                false
            ),
            "utility: networkservice"
        );
        assert_eq!(process_role(b"", false), "child");
    }

    #[test]
    fn format_memory_matches_pill_design() {
        assert_eq!(format_memory(0), "0 MB");
        assert_eq!(format_memory(412 * 1024 * 1024), "412 MB");
        assert_eq!(format_memory(1023 * 1024 * 1024), "1023 MB");
        assert_eq!(format_memory(1024 * 1024 * 1024), "1.0 GB");
        assert_eq!(
            format_memory((1.2 * 1024.0 * 1024.0 * 1024.0) as u64),
            "1.2 GB"
        );
    }

    #[test]
    fn smaps_pss_parses_without_matching_pss_anon() {
        let smaps = "Rss:               90000 kB\nPss:               54321 kB\nPss_Anon:          40000 kB\n";
        assert_eq!(parse_smaps_pss_bytes(smaps), Some(54321 * 1024));
        assert_eq!(parse_smaps_pss_bytes("Pss_Anon: 1 kB\n"), None);
        assert_eq!(parse_smaps_pss_bytes(""), None);
    }

    #[test]
    fn own_process_tree_memory_is_readable_on_linux() {
        // The test runner itself: /proc exists on the CI/dev
        // Linux this targets. Skip rather than fail elsewhere.
        if !std::path::Path::new("/proc/self/stat").exists() {
            return;
        }
        let bytes = process_tree_memory_bytes(std::process::id()).expect("own tree readable");
        assert!(bytes > 0, "a running process has nonzero memory");
        assert_eq!(process_tree_memory_bytes(u32::MAX), None);
    }
}
