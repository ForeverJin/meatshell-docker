"""Linux loopback regression test with ephemeral sshd, user keys and MCP profile."""
import getpass
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time

exe = Path(os.environ.get("MS_BIN", "target/debug/meatshell")).resolve()
with tempfile.TemporaryDirectory(dir=Path.cwd(),prefix="meatshell-agent-") as temp:
    root = Path(temp)
    for key in ["host", "user"]:
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", root/key], check=True)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    (root/"sshd_config").write_text(f"""ListenAddress 127.0.0.1
Port {port}
HostKey {root}/host
PidFile {root}/sshd.pid
AuthorizedKeysFile {root}/user.pub
PasswordAuthentication no
KbdInteractiveAuthentication no
AllowUsers {getpass.getuser()}
DisableForwarding yes
Subsystem sftp internal-sftp
""")
    key = " ".join((root/"host.pub").read_text().split()[:2])
    (root/"known_hosts").write_text(f"127.0.0.1:{port} {key}\n")
    session = dict(id="loop", name="Loop", host="127.0.0.1", port=port,
                   user=getpass.getuser(), auth="key", private_key_path=str(root/"user"), kind="ssh")
    (root/"sessions.json").write_text(json.dumps(dict(defaults_rev=3, sessions=[session],
        mcp_enabled=True, mcp_allow_commands=True, mcp_allow_file_transfers=True, mcp_use_saved_credentials=True)))
    def call(name, error=False, **args):
        req = dict(jsonrpc="2.0", method="tools/call", id=1,
                   params=dict(name=name, arguments=dict(saved_session_id="loop", **args)))
        proc = subprocess.run([exe, "--data-dir", root, "mcp", "serve"], input=json.dumps(req)+"\n",
                              text=True, capture_output=True, timeout=25, check=True)
        res = json.loads(proc.stdout)["result"]
        assert res["isError"] == error, (name, res)
        return res["structuredContent"]

    sshd = subprocess.Popen(["/usr/sbin/sshd", "-D", "-e", "-f", root/"sshd_config"])
    try:
        time.sleep(.25)
        assert call("test_connection")["connected"]
        assert call("get_system_info")["os"] == "linux"
        assert call("run_script", script='x=ok\necho "$x$Y"', env={"Y":"中文"}, cwd=temp)["stdout"] == "ok中文\n"
        results = call("run_commands", commands=["sleep 0.65; echo ok"]*2, timeout_seconds=1)["results"]
        assert [r["stdout"] for r in results] == ["ok\n"]*2, results
        folder = root/"files"
        folder.mkdir()
        f = folder/"sample.txt"
        f.write_bytes("test\r\n中文\r\n".encode("gbk"))
        target = dict(path=str(folder), pattern="*.txt")
        assert len(call("search_remote_files", **target)["matches"]) == 1
        assert call("search_remote_content", query="中文", **target)["matches"][0]["line"] == 2
        assert call("read_remote_text_file", path=str(f), start_line=2, line_numbers=True)["content"] == "2\t中文\r\n"
        args = dict(path=str(f), old_text="中文", new_text="测试")
        preview = call("edit_remote_text_file", dry_run=True, **args)
        assert not (folder/"sample.txt.bak").exists()
        call("edit_remote_text_file", error=True, expected_sha256="bad", **args)
        call("edit_remote_text_file", expected_sha256=preview["original_sha256"], **args)
        assert f.read_bytes().decode("gbk") == "test\r\n测试\r\n"
        assert (folder/"sample.txt.bak").read_bytes().decode("gbk") == "test\r\n中文\r\n"
        call("apply_remote_patch", path=str(f), patch="@@ -1 +1 @@\n-test\n+new\n", backup=False)
        assert f.read_bytes().decode("gbk") == "new\r\n测试\r\n"
        # Keep one MCP process alive. Run each step through a separate JSON-RPC request.
        with subprocess.Popen([exe, "--data-dir", root, "mcp", "serve"], stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True) as server:
            def tool(name, **args):
                if not name.startswith("terminal_") and name != "close_terminal":
                    args["saved_session_id"] = "loop"
                req = dict(jsonrpc="2.0", method="tools/call", id=2, params=dict(name=name,arguments=args))
                server.stdin.write(json.dumps(req)+"\n")
                server.stdin.flush()
                return json.loads(server.stdout.readline())["result"]["structuredContent"]
            first=tool("run_command",command='echo "$SSH_CONNECTION"')["stdout"]
            assert first.strip()
            assert tool("list_remote_files",path=str(folder))["entries"]
            assert tool("read_remote_text_file",path=str(f))["content"].startswith("new")
            second=tool("run_command",command='echo "$SSH_CONNECTION"')["stdout"]
            assert first==second, "connection was not reused"
            a = tool("run_commands", execution_mode="shared", shell="bash", cwd=temp, stop_on_error=False,
                     commands=["cd files", "x=中文", "printf $x; printf err >&2; false", "pwd"], return_cwd=True)
            assert a["failed"] == 1 and a["results"][2]["stdout"]=="中文" and a["results"][2]["stderr"]=="err", a
            assert a["results"][-1]["cwd"] == str(folder), a
            b = tool("run_commands", commands=["x=abc", "echo x=$x"])
            assert b["results"][1]["stdout"]=="x=\n", b
            c = tool("run_commands", execution_mode="shared", max_total_output_bytes=1024,
                     commands=["head -c 2048 /dev/zero | tr '\\0' x", "echo done"])
            assert c["truncated"] and c["completed"]==2 and len(c["results"][0]["stdout"])==1024, str(c)[:400]
            d = tool("run_commands", execution_mode="shared", timeout_seconds=1, stop_on_error=False,
                     commands=["sleep 3","echo should-not-run"])
            assert d["timed_out"] and d["stopped_early"], d
            for pty in (False, True):
                opened = tool("open_terminal", pty=pty, shell="bash", cwd=temp, timeout_seconds=4)
                assert "terminal_id" in opened, opened
                tid = dict(terminal_id=opened["terminal_id"])
                assert tool("terminal_exec", **tid, command="cd files; x=中文")["exit_code"]==0
                step = tool("terminal_exec", **tid, command='printf "$x"')
                assert step["stdout"]=="中文" and step["cwd"]==str(folder), step
                assert tool("terminal_exec", **tid, command='read -r y; echo "hello $y"', wait=False)["state"]=="running"
                assert tool("terminal_write", **tid, data="agent\n")["state"]=="running"
                got = tool("terminal_read", **tid, wait_ms=2000)
                assert "hello agent" in got["stdout"], got
                assert tool("close_terminal", **tid)["state"]=="closed"
                assert tool("terminal_read", **tid)["error"]["code"]=="TERMINAL_DISCONNECTED"
            # Standalone stdout and stderr decoders must survive a real read boundary.
            tid = dict(terminal_id=tool("open_terminal", shell="bash")["terminal_id"])
            command = (r"printf 'A\344'; printf 'B\346' >&2; read -r go; "
                       r"printf '\270\255'; printf '\226\207' >&2")
            assert tool("terminal_exec", **tid, command=command, wait=False)["state"] == "running"
            stdout = stderr = ""
            for _ in range(4):
                part = tool("terminal_read", **tid, wait_ms=1000)
                stdout += part["stdout"]
                stderr += part["stderr"]
                if stdout and stderr:
                    break
            assert (stdout, stderr) == ("A", "B"), (stdout, stderr)
            tool("terminal_write", **tid, data="go\n")
            for _ in range(5):
                part = tool("terminal_read", **tid, wait_ms=1000)
                stdout += part["stdout"]
                stderr += part["stderr"]
                if part["state"] == "ready":
                    break
            assert part["state"] == "ready" and (stdout, stderr) == ("A中", "B文"), part
            tool("terminal_exec", **tid, command="printf OLD", wait=False)
            time.sleep(.4)
            busy = tool("terminal_exec", **tid, command="printf NEW")
            assert busy["error"]["code"] == "TERMINAL_BUSY", busy
            old = tool("terminal_read", **tid, wait_ms=2000)
            assert old["stdout"] == "OLD", old
            if old["state"] == "running":
                assert tool("terminal_read", **tid, wait_ms=2000)["state"] == "ready"
            assert tool("terminal_exec", **tid, command="printf NEW")["stdout"] == "NEW"
            tool("close_terminal", **tid)
            print("PASS: split UTF-8 on both streams and unread async output isolation")
            extra=tool("run_commands",execution_mode="shared",commands=["exit 7","echo should-not-run"],stop_on_error=False)
            assert extra["stopped_early"] and extra["results"][0]["exit_code"]==7,extra
            ended=tool("open_terminal",shell="sh")
            expired=tool("terminal_exec",terminal_id=ended["terminal_id"],command="sleep 5",timeout_seconds=1)
            assert expired["state"]=="disconnected" and expired["timed_out"],expired
            revoked=tool("open_terminal",shell="sh")
            saved=(root/"sessions.json").read_text()
            (root/"sessions.json").write_text(json.dumps(dict(json.loads(saved),mcp_allow_commands=False)))
            denied=tool("terminal_exec",terminal_id=revoked["terminal_id"],command="echo no")
            assert denied["error"]["code"]=="PERMISSION_DENIED",denied
            (root/"sessions.json").write_text(saved)
            assert tool("terminal_read",terminal_id=revoked["terminal_id"])["error"]["code"]=="TERMINAL_DISCONNECTED"
            idle=tool("open_terminal", shell="sh", idle_timeout_seconds=1)
            time.sleep(1.2)
            assert tool("terminal_read", terminal_id=idle["terminal_id"])["error"]["code"]=="TERMINAL_DISCONNECTED"
            server.stdin.close()
            server.wait(timeout=4)
        print("PASS: isolated and shared batches, output and time limits, PTY, stdin, state, idle expiry")
        job = call("start_job", command="printf hello; exit 7")
        assert call("list_jobs")["jobs"][0]["job_id"] == job["job_id"]
        time.sleep(.5)
        assert call("poll_job", job_id=job["job_id"])["exit_code"] == 7
        out = call("read_job_output", job_id=job["job_id"], offset=1)
        assert out["next_offset"] == 5 and out["content"] == "ello"
        for suffix in ["", ".exit"]:
            Path(job["log_path"]+suffix).unlink()
        print("PASS: SSH, per-command budgets, scripts, SFTP search, GBK edits, patches and job recovery")
    finally:
        sshd.terminate()
        sshd.wait()
