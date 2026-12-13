use anyhow::{anyhow, Result};
use clap::{Parser, Subcommand};
use rcua_protocol::{SyncApplyRequest, SyncPlanRequest, SyncPlanResponse};
use rcua_server::{config::load_or_init_config, start_server, AppState};
use serde_json::{json, Value};
use std::path::PathBuf;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

#[derive(Parser)]
#[command(
    name = "rcua",
    about = "Remote Computer Use for Agent — Node Daemon & MCP Proxy"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Run the rcua node server in headless CLI mode (MCP + LAN Web Console)
    Serve {
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        port: Option<u16>,
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// Stdio-to-HTTP MCP proxy with transparent local `workspace_sync` support
    McpProxy {
        /// Base URL of the remote rcua node (e.g. http://192.168.1.50:9527)
        #[arg(long, env = "RCUA_URL")]
        url: String,
        /// Bearer authentication token from the target node's Web Console
        #[arg(long, env = "RCUA_TOKEN")]
        token: String,
    },
    /// One-shot incremental workspace sync from local machine to a remote rcua node
    Sync {
        #[arg(long, env = "RCUA_URL")]
        url: String,
        #[arg(long, env = "RCUA_TOKEN")]
        token: String,
        #[arg(long)]
        local: PathBuf,
        #[arg(long)]
        remote: String,
        #[arg(long, default_value_t = false)]
        delete_extraneous: bool,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Commands::Serve { host, port, config } => {
            tracing_subscriber::fmt()
                .with_env_filter(
                    tracing_subscriber::EnvFilter::try_from_default_env()
                        .unwrap_or_else(|_| "info".into()),
                )
                .init();

            let (mut cfg, cfg_path) = load_or_init_config(config.as_deref())?;
            if let Some(h) = host {
                cfg.listen_host = h;
            }
            if let Some(p) = port {
                cfg.listen_port = p;
            }
            let token = cfg.auth_token.clone();
            let state = AppState::from_config(cfg, cfg_path);
            let (addr, handle) = start_server(state).await?;
            println!("rcua node listening on http://{addr}");
            println!("Web Console : http://{addr}/");
            println!("MCP Endpoint: http://{addr}/mcp");
            println!("Auth Token  : {token}");
            tokio::signal::ctrl_c().await?;
            handle.abort();
            Ok(())
        }
        Commands::McpProxy { url, token } => run_mcp_proxy(&url, &token).await,
        Commands::Sync {
            url,
            token,
            local,
            remote,
            delete_extraneous,
        } => {
            let client = reqwest::Client::new();
            let summary =
                perform_remote_sync(&client, &url, &token, &local, &remote, delete_extraneous)
                    .await?;
            println!("{}", serde_json::to_string_pretty(&summary)?);
            Ok(())
        }
    }
}

async fn run_mcp_proxy(base_url: &str, token: &str) -> Result<()> {
    let base = base_url.trim_end_matches('/').to_string();
    let mcp_url = format!("{base}/mcp");
    let client = reqwest::Client::new();

    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut lines = BufReader::new(stdin).lines();

    let mut session = None;
    while let Some(line) = lines.next_line().await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(_) => continue,
        };

        let method = req
            .get("method")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let id = req.get("id").cloned();

        // Intercept local `workspace_sync` tool call so the local proxy can hash & push files.
        if method == "tools/call"
            && req.pointer("/params/name").and_then(|v| v.as_str()) == Some("workspace_sync")
        {
            if let Some(req_id) = id {
                let args = req
                    .pointer("/params/arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let resp = match handle_local_sync_tool(&client, &base, token, args).await {
                    Ok(summary) => json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "content": [{ "type": "text", "text": serde_json::to_string_pretty(&summary)? }]
                        }
                    }),
                    Err(err) => json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "isError": true,
                            "content": [{ "type": "text", "text": err.to_string() }]
                        }
                    }),
                };
                write_json_line(&mut stdout, &resp).await?;
            }
            continue;
        }

        // Forward to remote MCP Streamable HTTP endpoint
        let mut request = client
            .post(&mcp_url)
            .bearer_auth(token)
            .header("x-rcua-client", "rcua proxy");
        if method == "initialize" {
            session = None;
        }
        if let Some(key) = &session {
            request = request.header("mcp-session-id", key);
        }
        let http_resp = request.json(&req).send().await;

        match http_resp {
            Ok(r) if r.status().as_u16() == 202 => {
                // Notification accepted, no stdio response required
            }
            Ok(r) if r.status().is_success() => {
                if method == "initialize" {
                    session = r.headers().get("mcp-session-id").cloned();
                }
                let mut body: Value = r.json().await?;
                if method == "tools/list" {
                    inject_workspace_sync_tool(&mut body);
                }
                write_json_line(&mut stdout, &body).await?;
            }
            Ok(r) => {
                if let Some(req_id) = id {
                    let status = r.status();
                    let text = r.text().await.unwrap_or_default();
                    write_json_line(
                        &mut stdout,
                        &json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "error": { "code": -32000, "message": format!("Remote HTTP {status}: {text}") }
                        }),
                    )
                    .await?;
                }
            }
            Err(err) => {
                if let Some(req_id) = id {
                    write_json_line(
                        &mut stdout,
                        &json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "error": { "code": -32000, "message": format!("Network error: {err}") }
                        }),
                    )
                    .await?;
                }
            }
        }
    }

    Ok(())
}

fn inject_workspace_sync_tool(resp: &mut Value) {
    if let Some(tools) = resp
        .pointer_mut("/result/tools")
        .and_then(|v| v.as_array_mut())
    {
        tools.insert(
            1,
            json!({
                "name": "workspace_sync",
                "description": "Incrementally sync a local project directory (respecting .gitignore while preserving remote target/ and node_modules/ build caches) to an authorized directory on the remote computer.",
                "inputSchema": {
                    "type": "object",
                    "required": ["local_dir", "remote_dir"],
                    "properties": {
                        "local_dir": { "type": "string", "description": "Local project directory on this dev machine" },
                        "remote_dir": { "type": "string", "description": "Destination directory inside the remote node's allowed workspaces" },
                        "delete_extraneous": { "type": "boolean", "default": false }
                    }
                }
            }),
        );
    }
}

async fn handle_local_sync_tool(
    client: &reqwest::Client,
    base_url: &str,
    token: &str,
    args: Value,
) -> Result<Value> {
    let local_dir = args
        .get("local_dir")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("missing local_dir"))?;
    let remote_dir = args
        .get("remote_dir")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("missing remote_dir"))?;
    let delete_extraneous = args
        .get("delete_extraneous")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    perform_remote_sync(
        client,
        base_url,
        token,
        &PathBuf::from(local_dir),
        remote_dir,
        delete_extraneous,
    )
    .await
}

async fn perform_remote_sync(
    client: &reqwest::Client,
    base_url: &str,
    token: &str,
    local_dir: &PathBuf,
    remote_dir: &str,
    delete_extraneous: bool,
) -> Result<Value> {
    let base = base_url.trim_end_matches('/');
    let files = rcua_sync::scan_local_workspace(local_dir)?;
    let total_files = files.len();

    let plan_resp = client
        .post(format!("{base}/api/sync/plan"))
        .header("x-rcua-client", "rcua sync")
        .bearer_auth(token)
        .json(&SyncPlanRequest {
            target_dir: remote_dir.to_string(),
            files,
            delete_extraneous,
        })
        .send()
        .await?;

    if !plan_resp.status().is_success() {
        return Err(anyhow!(
            "sync plan failed ({}): {}",
            plan_resp.status(),
            plan_resp.text().await.unwrap_or_default()
        ));
    }
    let plan: SyncPlanResponse = plan_resp.json().await?;

    if plan.needed_paths.is_empty() && plan.delete_paths.is_empty() {
        return Ok(json!({
            "target_dir": plan.target_dir,
            "total_files": total_files,
            "unchanged_files": plan.unchanged_count,
            "uploaded_files": 0,
            "deleted_files": 0
        }));
    }

    let packed = rcua_sync::pack_files_for_upload(local_dir, &plan.needed_paths)?;
    let apply_resp = client
        .post(format!("{base}/api/sync/apply"))
        .header("x-rcua-client", "rcua sync")
        .bearer_auth(token)
        .json(&SyncApplyRequest {
            target_dir: plan.target_dir.clone(),
            files: packed,
            delete_paths: plan.delete_paths,
        })
        .send()
        .await?;

    if !apply_resp.status().is_success() {
        return Err(anyhow!(
            "sync apply failed ({}): {}",
            apply_resp.status(),
            apply_resp.text().await.unwrap_or_default()
        ));
    }
    let applied: Value = apply_resp.json().await?;
    Ok(json!({
        "total_files": total_files,
        "unchanged_files": plan.unchanged_count,
        "result": applied
    }))
}

async fn write_json_line(stdout: &mut tokio::io::Stdout, val: &Value) -> Result<()> {
    let line = format!("{}\n", serde_json::to_string(val)?);
    stdout.write_all(line.as_bytes()).await?;
    stdout.flush().await?;
    Ok(())
}
