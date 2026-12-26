use serde_json::{json, Value};

pub(crate) const INSTRUCTIONS: &str = "Select an authorized target with list_sessions, then check get_capabilities and get_system_info as needed. Use saved_session_id if your bridge consumes session_id. Use run_commands in isolated mode for independent checks, shared mode for a sequence with shared state, run_script for one script or open_terminal for state across calls. Close terminals when done. Use start_job for long work. Check timed_out, exit_code and truncated before continuing. Never blindly retry a timed-out mutation. Preview edits, check hashes and verify changes. Local paths are on the MCP server. Trust host keys through the operator UI only.";

pub(super) fn extend(tools: &mut Value) {
    let array = tools.as_array_mut().unwrap();
    let string = json!({"type":"string","minLength":1});
    let boolean = json!({"type":"boolean","default":false});
    let line = json!({"type":"integer","minimum":1});
    let timeout = json!({"type":"integer","minimum":1,"maximum":300,"default":30});
    let shell = json!({"type":"string","enum":["auto","sh","bash","powershell","pwsh","cmd"],"default":"auto"});
    let mut add = |name: &str, description: &str, mut props: Value, required: &[&str]| {
        props["session_id"] = string.clone();
        array.push(json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":props,"required":required,"additionalProperties":false}}));
    };
    add("get_capabilities","Check profile permissions for this session without connecting. Does not guarantee remote OS permissions.",json!({}),&[]);
    add(
        "test_connection",
        "Check SSH authentication and trust without running commands or accepting host keys.",
        json!({"timeout_seconds":timeout}),
        &[],
    );
    add("get_system_info","Probe OS, shell, architecture, CPU, memory, disks, encoding and common tools. Requires command permission.",json!({"timeout_seconds":timeout}),&[]);
    add("run_script","Execute one multiline script with shared shell state. Auto selects sh or Windows PowerShell. Use start_job for long work.",json!({"script":string,"timeout_seconds":timeout,"env":{"type":"object","additionalProperties":{"type":"string"}},"cwd":string,"max_output_bytes":{"type":"integer","minimum":1024,"maximum":4194304}}),&["script"]);
    add(
        "list_jobs",
        "List saved job metadata for this session. Use poll_job to refresh remote status.",
        json!({}),
        &[],
    );
    let search = json!({"path":string,"pattern":{"type":"string","description":"Filename glob, default *"},"max_depth":{"type":"integer","minimum":0,"maximum":16,"default":4},"limit":{"type":"integer","minimum":1,"maximum":500,"default":100},"timeout_seconds":timeout});
    add(
        "search_remote_files",
        "Search a bounded SFTP directory tree by filename glob. Does not descend into symlinks.",
        search.clone(),
        &["path"],
    );
    let mut content = search;
    content["query"] = string.clone();
    add("search_remote_content","Find literal case-sensitive text in small UTF-8 or GBK files over SFTP. Returns line numbers and bounded snippets.",content,&["path","query"]);
    let edit = json!({"path":string,"dry_run":boolean,"backup":{"type":"boolean","default":true},"expected_sha256":string,"timeout_seconds":timeout});
    let mut replace = edit.clone();
    replace["old_text"] = string.clone();
    replace["new_text"] = json!({"type":"string"});
    replace["expected_matches"] = json!({"type":"integer","minimum":1,"default":1});
    add("edit_remote_text_file","Replace exact text in one file only if match count agrees. Use dry_run first and send the returned original_sha256 as expected_sha256 when applying. Backup defaults on.",replace,&["path","old_text","new_text"]);
    let mut patch = edit;
    patch["patch"] = string.clone();
    add("apply_remote_patch","Apply a single-file unified diff at exact line numbers. Explicit path selects the file. Use dry_run and expected_sha256. No file creation, deletion or renames.",patch,&["path","patch"]);
    add("open_terminal","Create a private persistent shell. Auto chooses sh or Windows PowerShell. POSIX pty=true enables terminal input and merges stderr. Keep the returned terminal_id and close when done.", json!({"shell":shell,"cwd":string,"env":{"type":"object","additionalProperties":{"type":"string"}},"encoding":string,"pty":boolean,"timeout_seconds":timeout,"idle_timeout_seconds":{"type":"integer","minimum":1,"maximum":3600,"default":600}}),&[]);
    let mut terminal = |name: &str, description: &str, mut props: Value, fields: &[&str]| {
        props["terminal_id"] = string.clone();
        let mut required = vec!["terminal_id"];
        required.extend_from_slice(fields);
        array.push(json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":props,"required":required,"additionalProperties":false}}));
    };
    terminal("terminal_exec","Run a command in the existing shell. Use wait=false for interactive input, then terminal_write as needed and terminal_read until ready. New commands return TERMINAL_BUSY until the final read. Timeouts discard the terminal.",json!({"command":string,"timeout_seconds":timeout,"wait":{"type":"boolean","default":true},"max_output_bytes":{"type":"integer","minimum":1024,"maximum":2097152,"default":1048576}}),&["command"]);
    terminal("terminal_write","Send stdin exactly as supplied to a running program, including any desired newline. Use a POSIX PTY for Ctrl+C.",json!({"data":{"type":"string"}}),&["data"]);
    terminal("terminal_read","Consume buffered output and return running or ready state. wait_ms waits for output or completion.",json!({"wait_ms":{"type":"integer","minimum":0,"maximum":10000,"default":0}}),&[]);
    terminal(
        "close_terminal",
        "Close this terminal permanently, releasing the connection and shell state.",
        json!({}),
        &[],
    );
    for tool in array {
        let name = tool["name"].as_str().unwrap().to_owned();
        let props = &mut tool["inputSchema"]["properties"];
        if matches!(name.as_str(), "list_sessions" | "list_remote_files") {
            props["offset"] = json!({"type":"integer","minimum":0});
            props["limit"] = json!({"type":"integer","minimum":1,"maximum":1000});
            props["query"] = json!({"type":"string","description":"Case-insensitive name substring (or host for sessions)."});
        }
        match name.as_str() {
            "run_command" | "run_commands" | "run_script" | "start_job" => {
                props["shell"] = shell.clone();
                if name != "start_job" {
                    props["encoding"] = json!({"type":"string","description":"Override session output encoding (UTF-8, GBK, ...)."});
                }
                if name == "start_job" {
                    props["name"] = string.clone();
                    tool["description"]=json!("Launch a background job. Save job_id, use list_jobs after reconnect, poll_job for state and read_job_output for logs. Remote processes may outlive MCP.");
                } else if name == "run_commands" {
                    props["execution_mode"] =
                        json!({"type":"string","enum":["isolated","shared"],"default":"isolated"});
                    props["return_cwd"] = boolean.clone();
                    props["total_timeout_seconds"] =
                        json!({"type":"integer","minimum":1,"maximum":300,"default":300});
                    props["max_total_output_bytes"] = json!({"type":"integer","minimum":1024,"maximum":16777216,"default":4194304});
                    tool["description"]=json!("Up to 64 sequential commands. Default isolated uses independent shells. Use execution_mode=shared for cd, variables and activation across steps. Shared shell loss or timeout stops the batch. Each result includes index, status, streams and elapsed_ms.");
                }
            }
            "read_job_output" => {
                props["offset"] = json!({"type":"integer","minimum":0,"description":"Byte cursor for incremental reads. Overrides tail_lines. Continue with next_offset."});
            }
            "read_remote_text_file" => {
                props["start_line"] = line.clone();
                props["end_line"] = line.clone();
                props["line_numbers"] = boolean.clone();
                tool["description"]=json!("Read UTF-8 or GBK text. Inclusive 1-based line ranges use bounded whole-file reads. Use offset/max_bytes or tail_lines separately for large files.");
            }
            "get_session"
            | "list_sessions"
            | "list_remote_files"
            | "test_connection"
            | "get_capabilities"
            | "get_system_info"
            | "list_jobs"
            | "search_remote_files"
            | "search_remote_content"
            | "poll_job" => {
                tool["annotations"] = json!({"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":!matches!(name.as_str(),"list_sessions"|"get_session"|"get_capabilities"|"list_jobs")});
            }
            _ => {}
        }
        let fields: &[(&str, &str)] = match name.as_str() {
            "open_terminal" | "terminal_exec" | "terminal_read" | "terminal_write"
            | "close_terminal" => &[("terminal_id", "string"), ("state", "string")],
            "import_sessions" => &[
                ("added", "integer"),
                ("skipped", "integer"),
                ("dry_run", "boolean"),
            ],
            "list_sessions" => &[("sessions", "array")],
            "get_session" => &[("id", "string"), ("encoding", "string")],
            "get_capabilities" => &[
                ("commands", "boolean"),
                ("file_write", "boolean"),
                ("file_read", "boolean"),
            ],
            "get_system_info" => &[("os", "string"), ("architecture", "string")],
            "test_connection" => &[("connected", "boolean"), ("latency_ms", "integer")],
            "run_script" | "run_command" => &[
                ("stdout", "string"),
                ("stderr", "string"),
                ("timed_out", "boolean"),
                ("truncated", "boolean"),
            ],
            "run_commands" => &[("results", "array"), ("stopped_early", "boolean")],
            "list_jobs" => &[("jobs", "array")],
            "read_job_output" | "read_remote_text_file" => &[("content", "string")],
            "start_job" | "stop_job" | "poll_job" => &[("job_id", "string")],
            "search_remote_files" | "search_remote_content" => {
                &[("matches", "array"), ("truncated", "boolean")]
            }
            "edit_remote_text_file" | "apply_remote_patch" => &[
                ("original_sha256", "string"),
                ("changed", "boolean"),
                ("diff", "string"),
            ],
            "list_remote_files" => &[("entries", "array")],
            "write_remote_text_file" | "remote_file_op" => &[("path", "string")],
            "upload_file" | "download_file" => &[("transferred", "integer")],
            _ => &[],
        };
        let mut output = json!({"type":"object","properties":{"error":{"type":"object"}},"additionalProperties":true});
        for (field, kind) in fields {
            output["properties"][*field] = json!({"type":kind});
        }
        if matches!(name.as_str(), "run_command" | "run_script" | "poll_job") {
            output["properties"]["exit_code"] = json!({"type":["integer","null"]});
        }
        if name == "read_job_output" {
            output["properties"]["next_offset"] = json!({"type":"integer"});
        }
        tool["outputSchema"] = output;
    }
}

pub(crate) fn error(error: &anyhow::Error) -> Value {
    let message = format!("{error:#}");
    let lower = message.to_lowercase();
    let code = if lower.contains("terminal_disconnected") {
        "TERMINAL_DISCONNECTED"
    } else if lower.contains("terminal busy") {
        "TERMINAL_BUSY"
    } else if lower.contains("超时") || lower.contains("timed out") || lower.contains("timeout") {
        "TIMEOUT"
    } else if lower.contains("认证失败") || lower.contains("authentication failed") {
        "AUTHENTICATION_FAILED"
    } else if lower.contains("host key") || lower.contains("主机密钥") {
        "HOST_KEY"
    } else if lower.contains("disabled") || lower.contains("permission") {
        "PERMISSION_DENIED"
    } else if lower.contains("conflict") {
        "CONFLICT"
    } else if lower.contains("argument") || lower.contains("must be") {
        "INVALID_ARGUMENT"
    } else if lower.contains("not found") {
        "NOT_FOUND"
    } else {
        "TOOL_ERROR"
    };
    json!({"success":false,"error":{"code":code,"message":message,"retryable":false,"execution_state":"unknown"}})
}
