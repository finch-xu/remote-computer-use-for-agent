use anyhow::Result;
use rcua_protocol::{default_config_path, default_workspace_dir, NodeConfig};
use std::path::{Path, PathBuf};

pub fn load_or_init_config(custom_path: Option<&Path>) -> Result<(NodeConfig, PathBuf)> {
    let path = custom_path
        .map(PathBuf::from)
        .unwrap_or_else(default_config_path);

    let ws_dir = default_workspace_dir();
    if !ws_dir.exists() {
        let _ = std::fs::create_dir_all(&ws_dir);
    }

    if path.is_file() {
        let raw = std::fs::read_to_string(&path)?;
        let cfg: NodeConfig = serde_json::from_str(&raw)?;
        return Ok((cfg, path));
    }

    let cfg = NodeConfig::default();
    save_config(&cfg, &path)?;
    Ok((cfg, path))
}

pub fn save_config(cfg: &NodeConfig, path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(cfg)?;
    std::fs::write(path, json)?;
    Ok(())
}
