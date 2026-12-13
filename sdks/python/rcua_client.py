"""Zero-dependency Python 3 client SDK for rcua remote desktop nodes."""

from __future__ import annotations

import json
import os
import urllib.error
import urllib.parse
import urllib.request
from typing import Any, Dict, List, Optional


class RcuaError(RuntimeError):
    """Raised when an rcua remote node returns an HTTP or policy error."""


class RcuaClient:
    """Thin HTTP client for driving a remote rcua node from Python scripts or E2E tests."""

    def __init__(
        self,
        url: Optional[str] = None,
        token: Optional[str] = None,
        timeout: float = 120.0,
        client_name: str = "",
        client_version: str = "",
    ) -> None:
        self.base_url = (url or os.environ.get("RCUA_LOCAL_API") or "http://127.0.0.1:9527").rstrip("/")
        self.token = token or os.environ.get("RCUA_SCRIPT_TOKEN") or os.environ.get("RCUA_TOKEN") or ""
        self.timeout = timeout
        self.client_name = client_name
        self.client_version = client_version

    def _request(self, method: str, path: str, body: Optional[Dict[str, Any]] = None) -> Any:
        data = json.dumps(body).encode("utf-8") if body is not None else None
        req = urllib.request.Request(
            f"{self.base_url}{path}",
            data=data,
            method=method,
            headers={
                "Content-Type": "application/json",
                "X-RCUA-Client": "Python SDK",
                "X-RCUA-Client-Name": self.client_name,
                "X-RCUA-Client-Version": self.client_version,
                "Authorization": f"Bearer {self.token}",
            },
        )
        try:
            with urllib.request.urlopen(req, timeout=self.timeout) as resp:
                return json.loads(resp.read().decode("utf-8"))
        except urllib.error.HTTPError as exc:
            detail = exc.read().decode("utf-8", errors="replace")
            raise RcuaError(f"HTTP {exc.code} {method} {path}: {detail}") from exc

    def health(self) -> Dict[str, Any]:
        return self._request("GET", "/api/health")

    def node_info(self) -> Dict[str, Any]:
        return self._request("GET", "/api/node/info")

    def peers(self) -> Dict[str, Any]:
        return self._request("GET", "/api/peers")

    def exec(
        self,
        program: str,
        args: Optional[List[str]] = None,
        cwd: str = "~/rcua-workspaces",
        env: Optional[Dict[str, str]] = None,
        timeout_secs: int = 300,
    ) -> Dict[str, Any]:
        return self._request(
            "POST",
            "/api/processes/exec",
            {
                "program": program,
                "args": args or [],
                "cwd": cwd,
                "env": env or {},
                "timeout_secs": timeout_secs,
            },
        )

    def launch_app(
        self,
        program: str,
        cwd: str,
        args: Optional[List[str]] = None,
        enable_cdp: bool = False,
        cdp_port: int = 9222,
        wait_for_window_ms: int = 2500,
        image: Optional[Dict[str, Any]] = None,
    ) -> Dict[str, Any]:
        return self._request(
            "POST",
            "/api/apps/launch",
            {
                "image": image or {},
                "program": program,
                "args": args or [],
                "cwd": cwd,
                "enable_cdp": enable_cdp,
                "cdp_port": cdp_port,
                "rust_backtrace": True,
                "wait_for_window_ms": wait_for_window_ms,
            },
        )

    def logs(self, proc_id: str, cursor: int = 0, max_lines: int = 120) -> Dict[str, Any]:
        qs = urllib.parse.urlencode({"cursor": cursor, "max_lines": max_lines})
        return self._request("GET", f"/api/processes/{proc_id}/logs?{qs}")

    def stop_process(self, proc_id: str) -> Dict[str, Any]:
        return self._request("POST", f"/api/processes/{proc_id}/stop")

    def windows(self, app_id: Optional[str] = None) -> List[Dict[str, Any]]:
        qs = f"?app_id={urllib.parse.quote(app_id)}" if app_id else ""
        return self._request("GET", f"/api/apps/windows{qs}")["windows"]

    def observe(
        self,
        app_id: Optional[str] = None,
        window_id: Optional[str] = None,
        include_screenshot: bool = True,
        include_a11y: bool = True,
        coordinate_grid: bool = False,
        image: Optional[Dict[str, Any]] = None,
        since: Optional[str] = None,
    ) -> Dict[str, Any]:
        return self._request(
            "POST",
            "/api/gui/observe",
            {
                "image": image or {},
                "since": since,
                "app_id": app_id,
                "window_id": window_id,
                "include_screenshot": include_screenshot,
                "include_a11y": include_a11y,
                "coordinate_grid": coordinate_grid,
            },
        )

    def act_and_observe(
        self,
        actions: List[Dict[str, Any]],
        app_id: Optional[str] = None,
        window_id: Optional[str] = None,
        include_screenshot: bool = True,
        include_a11y: bool = True,
        image: Optional[Dict[str, Any]] = None,
        frame_id: Optional[str] = None,
    ) -> Dict[str, Any]:
        return self._request(
            "POST",
            "/api/gui/act",
            {
                "image": image or {},
                "frame_id": frame_id,
                "app_id": app_id,
                "window_id": window_id,
                "actions": actions,
                "include_screenshot": include_screenshot,
                "include_a11y": include_a11y,
            },
        )

    def wait_for(
        self,
        condition: str,
        app_id: Optional[str] = None,
        text: Optional[str] = None,
        timeout_ms: int = 5000,
    ) -> Dict[str, Any]:
        return self._request(
            "POST",
            "/api/gui/wait",
            {
                "app_id": app_id,
                "condition": condition,
                "text": text,
                "timeout_ms": timeout_ms,
            },
        )

    def crash_summary(self, proc_id: str) -> Dict[str, Any]:
        return self._request("GET", f"/api/debug/crash/{proc_id}")

    def run_script(
        self,
        runtime: str,
        code: str,
        cwd: str,
        args: Optional[List[str]] = None,
        timeout_secs: int = 60,
    ) -> Dict[str, Any]:
        return self._request(
            "POST",
            "/api/scripts/run",
            {
                "runtime": runtime,
                "code": code,
                "cwd": cwd,
                "args": args or [],
                "packages": [],
                "timeout_secs": timeout_secs,
            },
        )
