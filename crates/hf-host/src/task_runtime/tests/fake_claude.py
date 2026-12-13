#!/usr/bin/python3 -IS
# Scripted stand-in for the agent CLI, used only by crate unit tests.
# Behaviour comes from FAKE_STEPS (comma-separated); gates are unix sockets owned by the test.
import base64
import errno
import json
import os
import socket
import stat
import subprocess
import sys
import threading
import time


def watch_test_parent():
    expected = os.environ.get("FAKE_PARENT_PID")
    if not expected:
        return
    import time

    expected = int(expected)
    while os.getppid() == expected:
        time.sleep(0.05)
    os._exit(98)


if os.environ.get("FAKE_PARENT_PID"):
    threading.Thread(target=watch_test_parent, daemon=True).start()


def probe_descriptors():
    for fd in range(3, 256):
        try:
            os.fstat(fd)
        except OSError as error:
            if error.errno == errno.EBADF:
                continue
            sys.exit(97)
        sys.exit(97)


def gate(name):
    link = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    link.connect(os.path.join(os.environ["FAKE_GATES"], name))
    link.recv(1)
    return link


RECORD = {}


def record(raw=None, **fields):
    """FAKE_ARGV_LOG: one JSON object {argv, stdin_kind, stdin (base64), stdin_bytes}, rewritten on
    each update; the raw stdin bytes also go to <FAKE_ARGV_LOG>.stdin."""
    path = os.environ.get("FAKE_ARGV_LOG")
    if not path:
        return
    if raw is not None:
        with open(path + ".stdin", "wb") as handle:
            handle.write(raw)
    RECORD.update(fields)
    with open(path, "w") as handle:
        json.dump(RECORD, handle)


def stdin_kind():
    mode = os.fstat(0).st_mode
    if stat.S_ISFIFO(mode) or stat.S_ISSOCK(mode):
        return "pipe"
    if stat.S_ISCHR(mode):
        return "devnull" if os.fstat(0).st_rdev == os.stat("/dev/null").st_rdev else "tty"
    return "file"


def put(data, fd=1):
    """Writes every byte unbuffered and appends it to the test's log of what was emitted."""
    view = memoryview(data)
    while view:
        view = view[os.write(fd, view):]
    log = os.environ.get("FAKE_OUTLOG" if fd == 1 else "FAKE_ERRLOG")
    if log:
        with open(log, "ab") as handle:
            handle.write(data)


def emit(value):
    put(json.dumps(value).encode() + b"\n")


def pad_line(sid, index, size):
    message = {"id": "b%d" % index, "content": [{"type": "text", "text": "y" * size}]}
    return json.dumps({"type": "assistant", "session_id": sid, "message": message}).encode() + b"\n"


def padded(sid, total, size):
    """Whole lines of `size` characters, at least `total` bytes."""
    data, index = b"", 0
    while len(data) < total:
        data += pad_line(sid, 1000 + index, size)
        index += 1
    return data


def session():
    args = sys.argv
    return args[args.index("--session-id") + 1] if "--session-id" in args else ""


def text_line(sid, index):
    message = {"id": "m%d" % index, "content": [{"type": "text", "text": "x"}]}
    return json.dumps({"type": "assistant", "session_id": sid, "message": message}).encode() + b"\n"


def result(sid, failed):
    return {
        "type": "result",
        "subtype": "error_during_execution" if failed else "success",
        "is_error": failed,
        "session_id": sid,
        "result": "done",
    }


def background(sid, subtype, task_id, **fields):
    emit({"type": "system", "subtype": subtype, "session_id": sid, "task_id": task_id, **fields})


def descendant():
    with open(os.environ["FAKE_PIDFILE"], "w") as handle:
        handle.write(str(os.getpid()))
    gate("desc")
    sys.exit(0)


# Cooperative containment probes (test support only). Each probe registers itself over the
# oracle's unix socket (FAKE_ORACLE) as one JSON line {role, pid, ppid, lstart}, then touches a
# ready file, and holds until the oracle sends "exit" or closes the socket. The spawning step
# waits for the ready file, so every registration precedes whatever the step does next. No
# probe is ever signalled by the test: release is a command or an EOF.
def register(role):
    link = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    link.connect(os.environ["FAKE_ORACLE"])
    pid = str(os.getpid())
    start = subprocess.run(["/bin/ps", "-o", "lstart=", "-p", pid], capture_output=True, text=True)
    report = {"role": role, "pid": os.getpid(), "ppid": os.getppid(), "lstart": start.stdout.strip()}
    link.sendall(json.dumps(report).encode() + b"\n")
    return link


def hold(link):
    while True:
        data = link.recv(16)
        if not data or data.startswith(b"exit"):
            os._exit(0)


def touch(path):
    open(path, "w").close()


def probe(role, ready, gate_name):
    if role == "setsid":
        link = register("setsid")
        touch(ready)
        hold(link)
    mid = register("df-mid")
    if os.fork() == 0:
        mid.close()
        link = register("df-leaf")
        touch(ready)
        hold(link)
    # The intermediate exits at once, or when its gate is released, which reparents the leaf.
    if gate_name:
        gate(gate_name)
    os._exit(0)


def spawn_probe(role, arg, **options):
    ready = os.path.join(os.environ["FAKE_GATES"], "ready-%d-%s" % (os.getpid(), role))
    subprocess.Popen([sys.argv[0], "--probe", role, ready, arg], stdin=subprocess.DEVNULL, **options)
    for _ in range(1000):
        if os.path.exists(ready):
            return
        time.sleep(0.01)
    sys.exit(96)


def dump_environment(path):
    """The received environment as NUL-terminated key and value bytes, written atomically."""
    data = b"".join(key + b"\0" + value + b"\0" for key, value in os.environb.items())
    with open(path + ".tmp", "wb") as handle:
        handle.write(data)
    os.replace(path + ".tmp", path)


def serve(name):
    """Runs the commands the test sends over a gate socket, one JSON line each, as children of
    this agent, and answers each with its exit code and output (P01 oracle support)."""
    link = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    link.connect(os.path.join(os.environ["FAKE_GATES"], name))
    buffered = b""
    while True:
        while b"\n" not in buffered:
            data = link.recv(65536)
            if not data:
                return
            buffered += data
        line, _, buffered = buffered.partition(b"\n")
        request = json.loads(line)
        if request.get("exit"):
            return
        done = subprocess.run(request["cmd"], env=request["env"], cwd=request["cwd"], capture_output=True)
        reply = {"rc": done.returncode, "out": done.stdout.decode("utf-8", "replace"),
                 "err": done.stderr.decode("utf-8", "replace")}
        link.sendall(json.dumps(reply).encode() + b"\n")


def run(steps, sid):
    sys.stdin = sys.stdin
    for step in steps:
        name, _, arg = step.partition(":")
        if name == "read":
            sys.stdin.buffer.readline()
        elif name == "init":
            emit({"type": "system", "subtype": "init", "session_id": sid, "tools": [{"name": "Read"}]})
        elif name == "text":
            put(text_line(sid, 0))
        elif name == "lines":
            put(b"".join(text_line(sid, i) for i in range(int(arg))))
        elif name == "burst":
            for i in range(int(arg)):
                put(pad_line(sid, i, 1500))
        elif name in ("mib", "flood"):
            total = int(arg) * (1 << 20) if name == "mib" else int(arg)
            data = padded(sid, total, 4000)
            for offset in range(0, len(data), 65536):
                put(data[offset : offset + 65536])
        elif name == "capped":
            # One-shot shapes: no stdin is awaited; the run ends as soon as it has answered.
            emit({"type": "system", "subtype": "init", "session_id": sid, "tools": [{"name": "Read"}]})
            put(text_line(sid, 0))
            emit(result(sid, False))
            sys.stdout.flush()
            os._exit(0)
        elif name == "readall":
            data = sys.stdin.buffer.read()
            record(data, stdin=base64.b64encode(data).decode(), stdin_bytes=len(data))
        elif name == "prefix":
            # Reads only the first N bytes, then carries on without draining the rest.
            data = b""
            while len(data) < int(arg):
                chunk = os.read(0, int(arg) - len(data))
                if not chunk:
                    break
                data += chunk
            record(data, stdin=base64.b64encode(data).decode(), stdin_bytes=len(data))
        elif name == "earlyclose":
            os.close(0)
        elif name == "neverread":
            gate(arg)
        elif name == "noread":
            import time

            while True:
                time.sleep(1)
        elif name == "result":
            emit(result(sid, False))
        elif name == "background_replay":
            emit({"type": "system", "subtype": "init", "session_id": sid, "tools": [{"name": "Read"}]})
            emit({"type": "assistant", "session_id": sid, "message": {"content": [{"type": "tool_use", "id": "replay-tool", "name": "Bash", "input": {"command": "printf fixture"}}]}})
            emit({"type": "rate_limit_event", "session_id": sid, "rateLimitType": "five_hour_limit", "utilization": 0.25})
            emit({"type": "system", "subtype": "background_tasks_changed", "session_id": sid, "tasks": [{"task_id": "task-a", "run_id": "run-a", "task_type": "bash", "description": "untracked metadata"}]})
            background(sid, "task_started", "task-a", is_backgrounded=True)
            emit({"type": "user", "session_id": sid, "message": {"content": [{"type": "tool_result", "tool_use_id": "replay-tool", "content": "fixture result"}]}})
            emit({"type": "assistant", "session_id": sid, "message": {"content": [{"type": "text", "text": "first response"}]}})
            emit(result(sid, False))
            while sys.stdin.buffer.read(4096):
                pass
            background(sid, "task_updated", "task-a", patch={"status": "completed"})
            background(sid, "task_notification", "task-a", status="completed")
            emit({"type": "system", "subtype": "background_tasks_changed", "session_id": sid, "tasks": []})
            emit({"type": "system", "subtype": "init", "session_id": sid, "tools": [{"name": "Read"}]})
            emit({"type": "assistant", "session_id": sid, "message": {"content": [{"type": "text", "text": "settled response"}]}})
            emit({**result(sid, False), "result": "settled"})
            gate("a")
        elif name == "background_start":
            background(sid, "task_started", arg, is_backgrounded=True)
        elif name == "background_update":
            background(sid, "task_updated", arg, patch={"status": "completed"})
        elif name == "background_notification":
            background(sid, "task_notification", arg, status="completed")
        elif name == "selective_stop":
            target_task, target_run, target_tool = "task-a", "run-a", "target-tool"
            control_task, control_run, control_tool = "task-b", "run-b", "control-tool"
            request_id = "c" * 32
            emit({"type": "assistant", "session_id": sid, "message": {"id": "stop-root",
                 "content": [
                     {"type": "tool_use", "id": target_tool, "name": "Bash",
                      "input": {"command": "printf target"}},
                     {"type": "tool_use", "id": control_tool, "name": "Bash",
                      "input": {"command": "printf control"}},
                 ]}})
            background(sid, "task_started", target_task, is_backgrounded=True,
                       run_id=target_run, tool_use_id=target_tool)
            background(sid, "task_started", control_task, is_backgrounded=True,
                       run_id=control_run, tool_use_id=control_tool)
            emit({"type": "user", "session_id": sid, "message": {"content": [
                {"type": "tool_result", "tool_use_id": target_tool, "content": "target"},
                {"type": "tool_result", "tool_use_id": control_tool, "content": "control"},
            ]}})
            emit(result(sid, False))
            expected = ("{\"type\":\"control_request\",\"request_id\":\"" + request_id +
                        "\",\"request\":{\"subtype\":\"stop_task\",\"task_id\":\"" +
                        target_task + "\"}}\n").encode()
            actual = sys.stdin.buffer.readline(513)
            with open(os.path.join(os.environ["FAKE_GATES"], "stop-frame"), "wb") as handle:
                handle.write(actual)
            if actual != expected:
                sys.exit(93)
            background(sid, "task_updated", target_task, run_id=target_run,
                       patch={"status": "killed"})
            background(sid, "task_notification", target_task, run_id=target_run,
                       tool_use_id=target_tool, status="stopped")
            emit({"type": "control_response",
                  "response": {"subtype": "success", "request_id": request_id,
                               "response": {}}})
            background(sid, "task_updated", control_task, run_id=control_run,
                       patch={"status": "completed"})
            background(sid, "task_notification", control_task, run_id=control_run,
                       tool_use_id=control_tool, status="completed")
            emit({"type": "system", "subtype": "init", "session_id": sid,
                  "tools": [{"name": "Read"}]})
            put(text_line(sid, 9))
            emit(result(sid, False))
        elif name == "selective_stop_single":
            task_id, run_id, tool_id = "task-a", "run-a", "target-tool"
            emit({"type": "assistant", "session_id": sid, "message": {"id": "stop-root",
                 "content": [{"type": "tool_use", "id": tool_id, "name": "Bash",
                              "input": {"command": "printf target"}}]}})
            background(sid, "task_started", task_id, is_backgrounded=True,
                       run_id=run_id, tool_use_id=tool_id)
            emit({"type": "user", "session_id": sid, "message": {"content": [
                {"type": "tool_result", "tool_use_id": tool_id, "content": "target"}]}})
            emit(result(sid, False))
            actual = sys.stdin.buffer.readline(513)
            with open(os.path.join(os.environ["FAKE_GATES"], "stop-frame"), "wb") as handle:
                handle.write(actual)
            try:
                control = json.loads(actual)
                request_id = control["request_id"]
                valid = (
                    control == {"type": "control_request", "request_id": request_id,
                                "request": {"subtype": "stop_task", "task_id": task_id}}
                    and len(request_id) == 32
                    and all(char in "0123456789abcdef" for char in request_id)
                )
            except (ValueError, KeyError, TypeError):
                valid = False
                request_id = ""
            if not valid:
                sys.exit(93)
            background(sid, "task_updated", task_id, run_id=run_id,
                       patch={"status": "killed"})
            background(sid, "task_notification", task_id, run_id=run_id,
                       tool_use_id=tool_id, status="stopped")
            emit({"type": "control_response",
                  "response": {"subtype": "success", "request_id": request_id,
                               "response": {}}})
            put(text_line(sid, 9))
            emit({**result(sid, False), "result": "settled"})
        elif name == "background_natural":
            task_id, run_id, tool_id = "task-a", "run-a", "natural-tool"
            emit({"type": "assistant", "session_id": sid, "message": {"id": "natural-root",
                 "content": [{"type": "tool_use", "id": tool_id, "name": "Bash",
                              "input": {"command": "printf natural"}}]}})
            background(sid, "task_started", task_id, is_backgrounded=True,
                       run_id=run_id, tool_use_id=tool_id)
            emit({"type": "user", "session_id": sid, "message": {"content": [
                {"type": "tool_result", "tool_use_id": tool_id, "content": "natural"}]}})
            emit(result(sid, False))
            background(sid, "task_updated", task_id, run_id=run_id,
                       patch={"status": "completed"})
            background(sid, "task_notification", task_id, run_id=run_id,
                       tool_use_id=tool_id, status="completed")
            emit({"type": "system", "subtype": "init", "session_id": sid,
                  "tools": [{"name": "Read"}]})
            put(text_line(sid, 9))
            emit({**result(sid, False), "result": "natural settled"})
        elif name == "background_after_eof":
            while sys.stdin.buffer.read(4096):
                pass
            background(sid, "task_updated", arg, patch={"status": "completed"})
            background(sid, "task_notification", arg, status="completed")
        elif name == "partial_update_gate":
            put((f'{{"type":"system","subtype":"task_updated","session_id":"{sid}","task_id":"job-1","patch":').encode())
            gate(arg)
            put(b'{"status":"completed"}}\n')
        elif name == "result_fail":
            emit(result(sid, True))
        elif name == "garbage":
            put(b"this is not json\n")
        elif name == "partial":
            put(b'{"type":"resu')
        elif name == "stderr":
            put(b"e" * int(arg), 2)
        elif name == "gate":
            gate(arg)
        elif name == "serve":
            serve(arg)
        elif name == "dumpenv":
            dump_environment(os.environ["FAKE_ENVDUMP"])
        elif name == "eofwait":
            while sys.stdin.buffer.read(4096):
                pass
        elif name == "sleep":
            import time

            time.sleep(int(arg) / 1000.0)
        elif name == "descendant":
            subprocess.Popen(
                [sys.argv[0], "--descendant"],
                stdin=subprocess.DEVNULL,
                stdout=None,
                stderr=None,
            )
        elif name == "setsid_descendant":
            # arg "inherit": keep the agent's stdout and stderr; otherwise they are /dev/null.
            quiet = {} if arg == "inherit" else {"stdout": subprocess.DEVNULL, "stderr": subprocess.DEVNULL}
            spawn_probe("setsid", "", start_new_session=True, **quiet)
        elif name == "doublefork":
            # arg: gate name holding the intermediate alive; empty means it exits at once.
            quiet = {"stdout": subprocess.DEVNULL, "stderr": subprocess.DEVNULL}
            spawn_probe("df", arg, **quiet)
        elif name == "exit":
            sys.stdout.flush()
            os._exit(int(arg))


probe_descriptors()
if "--version" in sys.argv:
    if os.environ.get("FAKE_ENVDUMP"):
        dump_environment(os.environ["FAKE_ENVDUMP"] + ".version")
    print(os.environ.get("FAKE_VERSION", "2.1.322") + " (Claude Code)")
    sys.exit(0)
if "--descendant" in sys.argv:
    descendant()
if "--probe" in sys.argv:
    probe(*sys.argv[sys.argv.index("--probe") + 1 :][:3])
record(argv=sys.argv[1:], stdin_kind=stdin_kind())
with open(os.environ["FAKE_LOG"], "a") as log:
    log.write("start\n")
run(os.environ.get("FAKE_STEPS", "read,init,text,result,eofwait,exit:0").split(","), session())
sys.exit(0)
