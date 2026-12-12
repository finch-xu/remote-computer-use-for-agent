use anyhow::{anyhow, Context, Result};
use base64::Engine;
use ignore::WalkBuilder;
use rcua_policy::PolicyEngine;
use rcua_protocol::{
    SyncApplyRequest, SyncApplyResponse, SyncFileEntry, SyncPlanRequest, SyncPlanResponse,
    SyncUploadFile,
};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Directories that are preserved on the remote build machine and never overwritten/deleted by sync.
const PRESERVED_CACHE_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".rcua-scripts",
    ".vite",
    ".next",
    "dist",
    "build",
    "__pycache__",
    ".venv",
];

pub fn is_preserved_rel_path(rel: &str) -> bool {
    let norm = rel.replace('\\', "/");
    for seg in norm.split('/') {
        if PRESERVED_CACHE_DIRS.contains(&seg) {
            return true;
        }
    }
    false
}

/// Validate a relative path from a sync payload to prevent path traversal.
fn sanitize_rel_path(rel: &str) -> Result<PathBuf> {
    let p = Path::new(rel);
    let mut clean = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::Normal(s) => clean.push(s),
            Component::CurDir => {}
            _ => return Err(anyhow!("invalid relative sync path: {rel}")),
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(anyhow!("empty relative sync path"));
    }
    Ok(clean)
}

/// Scan a local directory respecting `.gitignore` and skipping preserved build caches.
pub fn scan_local_workspace(root: &Path) -> Result<Vec<SyncFileEntry>> {
    let mut entries = Vec::new();
    let walker = WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .filter_entry(|e| {
            if e.depth() == 0 {
                return true;
            }
            if let Some(name) = e.file_name().to_str() {
                if PRESERVED_CACHE_DIRS.contains(&name) {
                    return false;
                }
            }
            true
        })
        .build();

    for dent in walker {
        let dent = dent?;
        if !dent.file_type().map(|t| t.is_file()).unwrap_or(false) {
            continue;
        }
        let abs = dent.path();
        let rel = abs
            .strip_prefix(root)
            .with_context(|| format!("strip prefix for {}", abs.display()))?;
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if is_preserved_rel_path(&rel_str) {
            continue;
        }

        let bytes = fs::read(abs)?;
        let hash = blake3::hash(&bytes).to_hex().to_string();
        let meta = fs::metadata(abs)?;
        #[cfg(unix)]
        let executable = {
            use std::os::unix::fs::PermissionsExt;
            (meta.permissions().mode() & 0o111) != 0
        };
        #[cfg(not(unix))]
        let executable = false;

        entries.push(SyncFileEntry {
            rel_path: rel_str,
            blake3: hash,
            size: bytes.len() as u64,
            executable,
        });
    }
    entries.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    Ok(entries)
}

/// Pack requested relative files from a local workspace into zstd+base64 upload payloads.
pub fn pack_files_for_upload(root: &Path, rel_paths: &[String]) -> Result<Vec<SyncUploadFile>> {
    let mut out = Vec::with_capacity(rel_paths.len());
    for rel in rel_paths {
        let clean = sanitize_rel_path(rel)?;
        let abs = root.join(&clean);
        let bytes = fs::read(&abs).with_context(|| format!("read {}", abs.display()))?;
        let compressed = zstd::encode_all(bytes.as_slice(), 3)?;
        let b64 = base64::engine::general_purpose::STANDARD.encode(compressed);
        #[cfg(unix)]
        let executable = {
            use std::os::unix::fs::PermissionsExt;
            (fs::metadata(&abs)?.permissions().mode() & 0o111) != 0
        };
        #[cfg(not(unix))]
        let executable = false;

        out.push(SyncUploadFile {
            rel_path: rel.clone(),
            content_zstd_b64: b64,
            executable,
        });
    }
    Ok(out)
}

/// Compute which files need to be uploaded to a remote target directory.
pub fn compute_sync_plan(policy: &PolicyEngine, req: &SyncPlanRequest) -> Result<SyncPlanResponse> {
    let target_root = policy.validate_path(&req.target_dir, true)?;
    if !target_root.exists() {
        fs::create_dir_all(&target_root)?;
    }

    let existing = scan_local_workspace(&target_root).unwrap_or_default();
    let existing_map: HashMap<String, String> = existing
        .into_iter()
        .map(|f| (f.rel_path, f.blake3))
        .collect();

    let mut needed_paths = Vec::new();
    let mut unchanged_count = 0usize;
    let mut incoming_set = HashSet::new();

    for file in &req.files {
        let clean = sanitize_rel_path(&file.rel_path)?;
        let rel_norm = clean.to_string_lossy().replace('\\', "/");
        if is_preserved_rel_path(&rel_norm) {
            continue;
        }
        incoming_set.insert(rel_norm.clone());
        match existing_map.get(&rel_norm) {
            Some(hash) if hash == &file.blake3 => {
                unchanged_count += 1;
            }
            _ => needed_paths.push(rel_norm),
        }
    }

    let mut delete_paths = Vec::new();
    if req.delete_extraneous {
        for existing_path in existing_map.keys() {
            if !incoming_set.contains(existing_path) && !is_preserved_rel_path(existing_path) {
                delete_paths.push(existing_path.clone());
            }
        }
        delete_paths.sort();
    }

    Ok(SyncPlanResponse {
        target_dir: target_root.to_string_lossy().to_string(),
        needed_paths,
        unchanged_count,
        delete_paths,
    })
}

/// Apply compressed incremental file uploads into the validated remote workspace.
pub fn apply_sync_batch(
    policy: &PolicyEngine,
    req: &SyncApplyRequest,
) -> Result<SyncApplyResponse> {
    let target_root = policy.validate_path(&req.target_dir, true)?;
    fs::create_dir_all(&target_root)?;

    let mut written_files = 0usize;
    let mut bytes_written = 0u64;

    for file in &req.files {
        let clean = sanitize_rel_path(&file.rel_path)?;
        let rel_norm = clean.to_string_lossy().replace('\\', "/");
        if is_preserved_rel_path(&rel_norm) {
            continue;
        }
        let dest = target_root.join(&clean);
        let validated_dest = policy.validate_path(&dest.to_string_lossy(), true)?;
        if let Some(parent) = validated_dest.parent() {
            fs::create_dir_all(parent)?;
        }

        let compressed = base64::engine::general_purpose::STANDARD
            .decode(&file.content_zstd_b64)
            .with_context(|| format!("decode base64 for {rel_norm}"))?;
        let raw = zstd::decode_all(compressed.as_slice())
            .with_context(|| format!("decompress zstd for {rel_norm}"))?;

        fs::write(&validated_dest, &raw)?;
        #[cfg(unix)]
        if file.executable {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&validated_dest)?.permissions();
            perms.set_mode(perms.mode() | 0o111);
            fs::set_permissions(&validated_dest, perms)?;
        }

        written_files += 1;
        bytes_written += raw.len() as u64;
    }

    let mut deleted_files = 0usize;
    for rel in &req.delete_paths {
        let clean = sanitize_rel_path(rel)?;
        let rel_norm = clean.to_string_lossy().replace('\\', "/");
        if is_preserved_rel_path(&rel_norm) {
            continue;
        }
        let dest = target_root.join(&clean);
        if let Ok(validated_dest) = policy.validate_path(&dest.to_string_lossy(), true) {
            if validated_dest.is_file() {
                fs::remove_file(&validated_dest)?;
                deleted_files += 1;
            }
        }
    }

    policy.record_audit(
        "workspace_sync",
        &format!(
            "Synced {written_files} files ({bytes_written} bytes), deleted {deleted_files} in {}",
            target_root.display()
        ),
        true,
        None,
        None,
    );

    Ok(SyncApplyResponse {
        target_dir: target_root.to_string_lossy().to_string(),
        written_files,
        deleted_files,
        bytes_written,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rcua_protocol::{AllowedRoot, PolicyConfig};

    #[test]
    fn incremental_sync_preserves_target_cache_and_skips_unchanged() {
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();

        fs::create_dir_all(src.path().join("src")).unwrap();
        fs::write(src.path().join("src/main.rs"), "fn main() {}").unwrap();
        fs::write(src.path().join("Cargo.toml"), "[package]\nname='demo'").unwrap();

        // Simulate existing build cache on remote target
        fs::create_dir_all(dst.path().join("target/debug")).unwrap();
        fs::write(dst.path().join("target/debug/cached.o"), "cached-binary").unwrap();

        let mut cfg = PolicyConfig::default();
        cfg.allowed_roots = vec![AllowedRoot {
            path: dst.path().to_string_lossy().to_string(),
            read_only: false,
            label: None,
        }];
        let policy = PolicyEngine::new(cfg);

        let manifest = scan_local_workspace(src.path()).unwrap();
        assert_eq!(manifest.len(), 2);

        let plan = compute_sync_plan(
            &policy,
            &SyncPlanRequest {
                target_dir: dst.path().to_string_lossy().to_string(),
                files: manifest.clone(),
                delete_extraneous: true,
            },
        )
        .unwrap();
        assert_eq!(plan.needed_paths.len(), 2);
        assert_eq!(plan.unchanged_count, 0);

        let packed = pack_files_for_upload(src.path(), &plan.needed_paths).unwrap();
        let applied = apply_sync_batch(
            &policy,
            &SyncApplyRequest {
                target_dir: dst.path().to_string_lossy().to_string(),
                files: packed,
                delete_paths: plan.delete_paths,
            },
        )
        .unwrap();
        assert_eq!(applied.written_files, 2);
        assert!(dst.path().join("target/debug/cached.o").exists());

        // Second sync should detect 0 needed files!
        let plan2 = compute_sync_plan(
            &policy,
            &SyncPlanRequest {
                target_dir: dst.path().to_string_lossy().to_string(),
                files: manifest,
                delete_extraneous: true,
            },
        )
        .unwrap();
        assert_eq!(plan2.needed_paths.len(), 0);
        assert_eq!(plan2.unchanged_count, 2);
    }
}
