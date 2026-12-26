pub(super) use agent::{error, INSTRUCTIONS};
#[path = "agent.rs"]
mod agent;
use anyhow::Result;
use serde_json::{json, Value};

/// Alias for `session_id`. Claude desktop's remote-devices bridge consumes a
/// top-level `session_id` tool argument and does not forward it, so a client
/// behind such a bridge can send `saved_session_id` instead. Clients that
/// already send `session_id` are unaffected.
const SESSION_ID_ALIAS: &str = "saved_session_id";

pub(super) fn definitions() -> Value {
    let mut tools = base_definitions();
    agent::extend(&mut tools);
    for tool in tools.as_array_mut().expect("tool array") {
        let schema = &mut tool["inputSchema"];
        let Some(session_id) = schema["properties"].get_mut("session_id") else {
            continue;
        };
        session_id["description"] = json!(
            "Stable session id returned by list_sessions. Required unless saved_session_id is given."
        );
        schema["properties"][SESSION_ID_ALIAS] = json!({
            "type": "string",
            "description": "Same as session_id. Use this when your MCP client or bridge drops a session_id argument. Exactly one of session_id or saved_session_id is required."
        });
        if let Some(required) = schema["required"].as_array_mut() {
            required.retain(|key| key != "session_id");
        }
    }
    tools
}

fn base_definitions() -> Value {
    json!([
        {
            "name": "import_sessions",
            "description": "Preview or append sessions from a local MeatShell portable export, native JSON profile, or FinalShell export. Existing sessions/settings are preserved; duplicates are skipped. Returns counts only. Requires file-transfer permission; applying also requires server startup with --allow-config-import. Export files can contain recoverable credentials.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "local_path": { "type": "string", "minLength": 1, "description": "Export file path on the MCP server's machine (maximum 16 MiB)." },
                    "dry_run": { "type": "boolean", "default": true, "description": "Preview only unless explicitly false." }
                },
                "required": ["local_path"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false }
        },
        {
            "name": "list_sessions",
            "description": "List saved MeatShell sessions without exposing passwords, private keys, or other secrets. Sessions the user has not allowed for MCP access are omitted.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "group": { "type": "string", "description": "Optional exact session group filter." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "get_session",
            "description": "Get non-secret connection metadata for one saved MeatShell session.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": "Stable session id returned by list_sessions." }
                },
                "required": ["session_id"],
                "additionalProperties": false
            }
        },
        {
            "name": "run_command",
            "description": "Execute one non-interactive command on a saved SSH session. Each call gets a fresh shell. Use cwd/env to initialize it, shared run_commands for dependent steps, or open_terminal for state across calls. Requires the MCP saved-credentials and arbitrary-command permissions.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": "Stable session id returned by list_sessions." },
                    "command": { "type": "string", "minLength": 1 },
                    "cwd": { "type": "string", "description": "Directory to enter before running the command (shell-quoted)." },
                    "env": {
                        "type": "object",
                        "description": "Environment variables to set for this command. Names must match [A-Za-z_][A-Za-z0-9_]*.",
                        "additionalProperties": { "type": "string" }
                    },
                    "timeout_seconds": { "type": "integer", "minimum": 1, "maximum": 300, "default": 30 },
                    "max_output_bytes": { "type": "integer", "minimum": 1024, "maximum": 4194304, "default": 1048576 }
                },
                "required": ["session_id", "command"],
                "additionalProperties": false
            }
        },
        {
            "name": "run_commands",
            "description": "Execute up to 64 non-interactive commands sequentially over one SSH connection. Much faster than repeated run_command calls and runs every command in the same cwd/env. Set stop_on_error=false to keep going after a failing command. Requires the MCP saved-credentials and arbitrary-command permissions.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "commands": { "type": "array", "minItems": 1, "maxItems": 64, "items": { "type": "string", "minLength": 1 } },
                    "cwd": { "type": "string" },
                    "env": {
                        "type": "object",
                        "additionalProperties": { "type": "string" }
                    },
                    "stop_on_error": { "type": "boolean", "default": true },
                    "timeout_seconds": { "type": "integer", "minimum": 1, "maximum": 300, "default": 30, "description": "Per-command timeout." },
                    "max_output_bytes": { "type": "integer", "minimum": 1024, "maximum": 4194304, "default": 1048576, "description": "Per-command stdout and stderr limit." }
                },
                "required": ["session_id", "commands"],
                "additionalProperties": false
            }
        },
        {
            "name": "start_job",
            "description": "Start a command in the background on a saved SSH session and return a job id. Output goes to a remote log file; poll_job reports state and exit code, read_job_output returns the tail, stop_job kills the process group. Jobs live in the running MCP server's memory (a restart forgets them; remote processes keep running). Requires the MCP saved-credentials and arbitrary-command permissions.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "command": { "type": "string", "minLength": 1 },
                    "cwd": { "type": "string" },
                    "env": {
                        "type": "object",
                        "additionalProperties": { "type": "string" }
                    }
                },
                "required": ["session_id", "command"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false }
        },
        {
            "name": "poll_job",
            "description": "Report whether a background job is running, exited, or stopped, and its exit code when known.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "job_id": { "type": "string", "minLength": 1 }
                },
                "required": ["session_id", "job_id"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false }
        },
        {
            "name": "read_job_output",
            "description": "Return the last N lines (default 100) of a background job's log.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "job_id": { "type": "string", "minLength": 1 },
                    "tail_lines": { "type": "integer", "minimum": 1, "maximum": 10000, "default": 100 }
                },
                "required": ["session_id", "job_id"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false }
        },
        {
            "name": "stop_job",
            "description": "Stop a verified job tree (Windows taskkill or POSIX signals). Unknown process identity prevents termination. Logs remain readable.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "job_id": { "type": "string", "minLength": 1 }
                },
                "required": ["session_id", "job_id"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false }
        },
        {
            "name": "list_remote_files",
            "description": "List a remote directory over MeatShell SFTP without exposing credentials.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "path": { "type": "string", "default": "." },
                    "timeout_seconds": { "type": "integer", "minimum": 1, "maximum": 300, "default": 30 }
                },
                "required": ["session_id"],
                "additionalProperties": false
            }
        },
        {
            "name": "read_remote_text_file",
            "description": "Read a bounded UTF-8 text file over MeatShell SFTP. Without offset/max_bytes/tail_lines the whole file is read under the built-in editor limits (512 KiB, 10000 lines). With them, a bounded window is read instead: offset+max_bytes for a range, or tail_lines for the end of a log.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "path": { "type": "string", "minLength": 1 },
                    "offset": { "type": "integer", "minimum": 0, "description": "Byte offset to start reading from." },
                    "max_bytes": { "type": "integer", "minimum": 1, "maximum": 4194304, "default": 262144 },
                    "tail_lines": { "type": "integer", "minimum": 1, "maximum": 10000, "description": "Return only the last N lines of the trailing max_bytes window." },
                    "timeout_seconds": { "type": "integer", "minimum": 1, "maximum": 300, "default": 30 }
                },
                "required": ["session_id", "path"],
                "additionalProperties": false
            }
        },
        {
            "name": "write_remote_text_file",
            "description": "Write a UTF-8 text file over SFTP without needing a local file on the server. The write is atomic (temp file + rename), preserves the existing mode, and can move the previous version to <path>.bak first. Maximum 1 MiB; use upload_file for larger payloads. Requires the MCP file-transfer permission.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "path": { "type": "string", "minLength": 1 },
                    "content": { "type": "string" },
                    "backup": { "type": "boolean", "default": false, "description": "Move the existing file to <path>.bak before writing." },
                    "timeout_seconds": { "type": "integer", "minimum": 1, "maximum": 300, "default": 120 }
                },
                "required": ["session_id", "path", "content"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": true, "openWorldHint": false }
        },
        {
            "name": "remote_file_op",
            "description": "Stat, create a directory, rename/move, or delete one remote path over SFTP. stat reports exists/is_directory/size/mode and succeeds with exists=false for a missing path. delete requires --allow-remote-delete at server startup and refuses directories unless recursive=true; root-like paths are always refused. Requires the MCP file-transfer permission.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "op": { "type": "string", "enum": ["stat", "mkdir", "rename", "delete"] },
                    "path": { "type": "string", "minLength": 1 },
                    "to": { "type": "string", "minLength": 1, "description": "Destination path; required for rename." },
                    "recursive": { "type": "boolean", "default": false, "description": "For delete: remove a directory and its contents." },
                    "timeout_seconds": { "type": "integer", "minimum": 1, "maximum": 300, "default": 120 }
                },
                "required": ["session_id", "op", "path"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false }
        },
        {
            "name": "upload_file",
            "description": "Upload one file from the MCP server filesystem to a remote directory over MeatShell SFTP. Requires the MCP file-transfer permission.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "local_path": { "type": "string", "minLength": 1 },
                    "remote_directory": { "type": "string", "minLength": 1 },
                    "timeout_seconds": { "type": "integer", "minimum": 1, "maximum": 300, "default": 120 }
                },
                "required": ["session_id", "local_path", "remote_directory"],
                "additionalProperties": false
            }
        },
        {
            "name": "download_file",
            "description": "Download one remote file into an existing directory on the MCP server over MeatShell SFTP. Existing files are not overwritten. Requires the MCP file-transfer permission.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "remote_path": { "type": "string", "minLength": 1 },
                    "local_directory": { "type": "string", "minLength": 1 },
                    "timeout_seconds": { "type": "integer", "minimum": 1, "maximum": 300, "default": 120 }
                },
                "required": ["session_id", "remote_path", "local_directory"],
                "additionalProperties": false
            }
        }
    ])
}

pub(super) async fn call_mcp(
    name: &str,
    arguments: &Value,
    allow_config_import: bool,
    allow_remote_delete: bool,
) -> Result<Value> {
    crate::automation::call(
        name,
        arguments,
        crate::automation::Frontend::Mcp {
            allow_config_import,
            allow_remote_delete,
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definitions_do_not_expose_secret_arguments() {
        let text = definitions().to_string();
        assert!(!text.contains("\"password\":"));
        assert!(!text.contains("\"private_key_inline\":"));
        assert!(text.contains("run_command"));
    }

    const ID: &str = "4c6646ef-c12e-4544-8791-704c2cd7f9c3";

    fn tools() -> Vec<Value> {
        definitions().as_array().unwrap().clone()
    }

    fn name(tool: &Value) -> &str {
        tool["name"].as_str().unwrap()
    }

    /// A valid value for one advertised property, derived from its schema.
    fn sample(key: &str, property: &Value) -> Value {
        match property["type"].as_str().unwrap() {
            "string" if crate::automation::SESSION_ID_KEYS.contains(&key) => json!(ID),
            // Enum properties must use one of their advertised values.
            "string" => property
                .get("enum")
                .and_then(|values| values.get(0))
                .cloned()
                .unwrap_or_else(|| json!(format!("sample-{key}"))),
            "integer" => property
                .get("default")
                .or_else(|| property.get("minimum"))
                .cloned()
                .unwrap_or(json!(1)),
            "boolean" => property.get("default").cloned().unwrap_or(json!(true)),
            "array" => json!([sample(key, &property["items"])]),
            "object" => json!({}),
            other => panic!("unhandled schema type {other} for {key}"),
        }
    }

    fn required(tool: &Value) -> Vec<String> {
        tool["inputSchema"]["required"]
            .as_array()
            .map(|keys| {
                keys.iter()
                    .map(|key| key.as_str().unwrap().to_string())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn has_session_id(tool: &Value) -> bool {
        tool["inputSchema"]["properties"]
            .get("session_id")
            .is_some()
    }

    /// Required properties, plus `session_id` for session tools.
    fn minimal_arguments(tool: &Value) -> serde_json::Map<String, Value> {
        let properties = &tool["inputSchema"]["properties"];
        let mut keys = required(tool);
        if has_session_id(tool) {
            keys.push("session_id".into());
        }
        keys.into_iter()
            .map(|key| {
                let value = sample(&key, &properties[&key]);
                (key, value)
            })
            .collect()
    }

    #[test]
    fn every_tool_accepts_its_minimal_schema_shaped_arguments() {
        for tool in tools() {
            let args = Value::Object(minimal_arguments(&tool));
            crate::automation::validate_arguments(name(&tool), &args)
                .unwrap_or_else(|e| panic!("{}({args}): {e:#}", name(&tool)));
        }
    }

    #[test]
    fn every_tool_accepts_all_advertised_properties() {
        for tool in tools() {
            let args: serde_json::Map<String, Value> = tool["inputSchema"]["properties"]
                .as_object()
                .unwrap()
                .iter()
                .filter(|(key, _)| key.as_str() != SESSION_ID_ALIAS)
                .map(|(key, property)| (key.clone(), sample(key, property)))
                .collect();
            let args = Value::Object(args);
            crate::automation::validate_arguments(name(&tool), &args)
                .unwrap_or_else(|e| panic!("{}({args}): {e:#}", name(&tool)));
        }
    }

    #[test]
    fn every_required_argument_is_enforced() {
        for tool in tools() {
            let mut keys = required(&tool);
            if has_session_id(&tool) {
                keys.push("session_id".into());
            }
            for key in keys {
                let mut args = minimal_arguments(&tool);
                args.remove(&key);
                let err = crate::automation::validate_arguments(name(&tool), &Value::Object(args))
                    .expect_err(&format!("{} accepted arguments without {key}", name(&tool)));
                assert!(err.to_string().contains(&key), "{}: {err:#}", name(&tool));
            }
        }
    }

    #[test]
    fn session_tools_advertise_and_accept_the_alias() {
        let session_tools: Vec<Value> = tools().into_iter().filter(has_session_id).collect();
        let names: Vec<&str> = session_tools.iter().map(name).collect();
        assert_eq!(
            names,
            [
                "get_session",
                "run_command",
                "run_commands",
                "start_job",
                "poll_job",
                "read_job_output",
                "stop_job",
                "list_remote_files",
                "read_remote_text_file",
                "write_remote_text_file",
                "remote_file_op",
                "upload_file",
                "download_file",
                "get_capabilities",
                "test_connection",
                "get_system_info",
                "run_script",
                "list_jobs",
                "search_remote_files",
                "search_remote_content",
                "edit_remote_text_file",
                "apply_remote_patch",
                "open_terminal"
            ]
        );
        assert!(crate::automation::SESSION_ID_KEYS.contains(&SESSION_ID_ALIAS));
        for tool in &session_tools {
            let schema = &tool["inputSchema"];
            assert_eq!(schema["properties"][SESSION_ID_ALIAS]["type"], "string");
            assert_eq!(schema["additionalProperties"], false);
            let mut args = minimal_arguments(tool);
            args.remove("session_id");
            args.insert(SESSION_ID_ALIAS.into(), json!(ID));
            crate::automation::validate_arguments(name(tool), &Value::Object(args))
                .unwrap_or_else(|e| panic!("{} via alias: {e:#}", name(tool)));
        }
    }

    #[test]
    fn non_session_tools_are_unchanged() {
        for tool in tools().iter().filter(|tool| !has_session_id(tool)) {
            assert!(tool["inputSchema"]["properties"]
                .get(SESSION_ID_ALIAS)
                .is_none());
        }
        let import = tools()
            .into_iter()
            .find(|tool| name(tool) == "import_sessions")
            .unwrap();
        assert_eq!(required(&import), ["local_path"]);
    }
}
