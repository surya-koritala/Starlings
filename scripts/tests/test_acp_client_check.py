import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import acp_client_check as acp

SCRIPT = Path(__file__).resolve().parents[1] / "acp_client_check.py"
TOOLS = [{"type": "function", "function": {"name": "delete_file"}}]


def body(*roles):
    messages = [{"role": role, "content": "x"} for role in ("system", "user", *roles)]
    return {"tools": TOOLS, "messages": messages}


class ScriptedModelTest(unittest.TestCase):
    def test_lists_then_deletes_then_answers_with_the_last_result(self):
        self.assertEqual(acp.reply_for(body())["tool"][0], "list_directory")
        self.assertEqual(acp.reply_for(body("assistant", "tool"))["tool"],
                         ("delete_file", {"path": "victim.txt"}))
        final = body("assistant", "tool", "assistant", "tool")
        final["messages"][-1]["content"] = "denied: no"
        self.assertEqual(acp.reply_for(final)["content"], f"{acp.DONE}: denied: no")
        self.assertEqual(acp.reply_for({"messages": []}), {"content": "ok"})

    def test_streamed_tool_call_is_sse_with_an_indexed_call(self):
        lines = acp.completion({"tool": ("delete_file", {"path": "a"})}, True, 3).decode().split("\n\n")
        first = json.loads(lines[0].removeprefix("data: "))
        call = first["choices"][0]["delta"]["tool_calls"][0]
        self.assertEqual((call["index"], call["id"]), (0, "call-3"))
        self.assertEqual(json.loads(call["function"]["arguments"]), {"path": "a"})
        self.assertEqual(lines[-2], "data: [DONE]")
        plain = json.loads(acp.completion({"content": "hi"}, False, 1))
        self.assertEqual(plain["choices"][0]["message"]["content"], "hi")


class TapAndCheckTest(unittest.TestCase):
    def test_tap_relays_and_logs_both_directions(self):
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "wire.jsonl"
            echo = [sys.executable, "-c", "import sys\nfor l in sys.stdin: print(l.strip().upper(), flush=True)"]
            done = subprocess.run([sys.executable, str(SCRIPT), "tap", str(log), *echo],
                                  input='{"a":1}\n', capture_output=True, text=True, timeout=30)
            self.assertEqual(done.stdout, '{"A":1}\n')
            self.assertEqual(acp.transcript(log), [("client->agent", {"a": 1}), ("agent->client", {"A": 1})])

    def test_check_requires_the_round_trip_and_the_outcome(self):
        with tempfile.TemporaryDirectory() as directory:
            workspace = Path(directory)
            (workspace / "keep.txt").write_text("keep")
            ask = {"jsonrpc": "2.0", "id": 1, "method": "session/request_permission",
                   "params": {"toolCall": {"kind": "delete"}}}
            wire = [("client->agent", {"id": 0, "method": "initialize"}),
                    ("client->agent", {"id": 1, "method": "session/new"}),
                    ("client->agent", {"id": 2, "method": "session/prompt"}),
                    ("agent->client", ask),
                    ("client->agent", {"id": 1, "result": {"outcome": {"outcome": "selected", "optionId": "allow"}}}),
                    ("agent->client", {"id": 2, "result": {"stopReason": "end_turn"}})]
            result = {"exit": 0, "stdout": acp.DONE, "stderr": "", "workspace": workspace, "wire": wire}
            self.assertEqual(acp.check(result, allow=True), [])
            self.assertTrue(any("allow" in p for p in acp.check(result, allow=False)))
            result["wire"] = [entry for entry in wire if entry[1] is not ask]
            self.assertTrue(any("request_permission" in p for p in acp.check(result, allow=True)))


if __name__ == "__main__":
    unittest.main()
