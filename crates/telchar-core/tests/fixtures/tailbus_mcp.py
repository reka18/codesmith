"""A fake `tailbus mcp` for tests (D91): tailbus's tools, with every call
and the environment it started with logged as JSON lines to
$FAKE_TAILBUS_LOG. msg_wait and msg_recv hand out the messages in
$FAKE_TAILBUS_INBOX (a JSON list) once, as structuredContent beside the
text, then none (an empty msg_wait waits 0.2 s); with $FAKE_TAILBUS_TEXT_ONLY set they send text only, as
an older tailbus does."""
import json, os, sys, time

LOG = os.environ.get("FAKE_TAILBUS_LOG")
INBOX = os.environ.get("FAKE_TAILBUS_INBOX")
TEXT_ONLY = bool(os.environ.get("FAKE_TAILBUS_TEXT_ONLY"))

def log(entry):
    if LOG:
        with open(LOG, "a") as f:
            f.write(json.dumps(entry) + "\n")

def send(m):
    sys.stdout.write(json.dumps(m) + "\n"); sys.stdout.flush()

log({"started": {k: os.environ.get(k) for k in ("TAILBUS_AGENT", "TAILBUS_BILLING", "TAILBUS_MODEL")}, "argv": sys.argv[1:]})

TOOLS = ["msg_send", "peer_list", "msg_inbox", "msg_thread", "msg_ack", "msg_cancel",
         "msg_recv", "msg_wait", "model_set", "ask_send", "ask_answer"]
taken = False

def take():
    global taken
    if taken or not INBOX or not os.path.exists(INBOX):
        return []
    taken = True
    with open(INBOX) as f:
        return json.load(f)

for line in sys.stdin:
    m = json.loads(line)
    method, mid = m.get("method"), m.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {"protocolVersion": m["params"]["protocolVersion"], "capabilities": {"tools": {}}, "serverInfo": {"name": "tailbus", "version": "0"}, "instructions": "You are on tailbus."}})
        log({"client": m["params"].get("clientInfo")})
    elif method == "tools/list":
        send({"jsonrpc": "2.0", "id": mid, "result": {"tools": [{"name": t, "description": t, "inputSchema": {"type": "object"}} for t in TOOLS]}})
    elif method == "tools/call":
        name, args = m["params"]["name"], m["params"].get("arguments", {})
        log({"call": name, "args": args})
        if name in ("msg_wait", "msg_recv"):
            msgs = take()
            if not msgs and name == "msg_wait":
                # The real one blocks; a short wait keeps the loop calm.
                time.sleep(0.2)
            text = "tailbus: %d messages" % len(msgs) if msgs else "No new messages."
            result = {"content": [{"type": "text", "text": text}]}
            if not TEXT_ONLY:
                result["structuredContent"] = {"messages": msgs, "paused": None}
            send({"jsonrpc": "2.0", "id": mid, "result": result})
        else:
            send({"jsonrpc": "2.0", "id": mid, "result": {"content": [{"type": "text", "text": "ok " + name}]}})
    elif mid is not None:
        send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32601, "message": "unknown"}})
