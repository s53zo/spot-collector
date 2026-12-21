"""Replay the Python tests' actual engine calls through the Rust test build.

Run from the checkout with Python 3 and Cargo on PATH. This executes the
unmodified unittest assertions as well as a differential decision check.
"""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import spot_processing as ref


def decision(outputs, fields):
    fields = fields or {}
    return {
        "reason": fields.get("reason", "pass" if outputs else "rejected"),
        "basis": fields.get("frequency_basis", "-"),
        "held": fields.get("held", False),
        "output": list(outputs[0]) if outputs else None,
        "call": fields.get("call", ""),
        "frequency": fields.get("frequency_hz", 0),
        "candidate": fields.get("call_candidate") or "",
        "call_support": fields.get("call_support", 0),
        "support": fields.get("support", 0),
        "required": fields.get("required", 2 if fields else 0),
        "occupant": fields.get("occupant", ""),
        "occupant_support": fields.get("occupant_support", 0),
    }


def capture(stream):
    processor = ref.SpotProcessor
    process, drain, reset = processor.process, processor.drain_local_holds, processor.reset_source
    serial = 0

    def write(engine, **row):
        nonlocal serial
        if not hasattr(engine, '_trace_id'):
            serial += 1
            engine._trace_id = serial
            engine._trace_config = {}
            engine._trace_repeats = -1
        if engine.config != engine._trace_config:
            row["cfg"] = engine._trace_config = dict(engine.config)
        row["id"] = engine._trace_id
        row["test"] = current[0]
        row["clear"] = engine._trace_repeats > 0 and not engine._trace_before
        engine._trace_repeats = len(engine.repeats)
        stream.write(json.dumps(row) + "\n")

    def start(engine):
        engine._trace_before = len(engine.repeats)
        return engine.clock()

    def feed(engine, source_id, role, line, history=False):
        now = start(engine)
        result = process(engine, source_id, role, line, history)
        write(engine, now=now, source=source_id, role=role, line=list(line),
              history=history, expected=decision(result, engine.last_evaluation))
        return result

    def release(engine, force=False):
        now = start(engine)
        events = drain(engine, force)
        write(engine, now=now, drain=force, expected=[
            [event["source"], list(event["input"]), decision(event["outputs"], event["evaluation"])]
            for event in events])
        return events

    def disconnect(engine, source_id):
        now = start(engine)
        reset(engine, source_id)
        write(engine, now=now, reset=source_id)

    processor.process, processor.drain_local_holds, processor.reset_source = feed, release, disconnect
    current = [""]

    class Result(unittest.TextTestResult):
        def startTest(self, test):
            current[0] = test.id()
            super().startTest(test)

    suite = unittest.defaultTestLoader.discover("tests")
    try:
        result = unittest.TextTestRunner(resultclass=Result).run(suite)
        if not result.wasSuccessful():
            sys.exit(1)
    finally:
        processor.process, processor.drain_local_holds, processor.reset_source = process, drain, reset


if __name__ == "__main__":
    import os
    with tempfile.TemporaryDirectory() as folder:
        trace = Path(folder) / "events.jsonl"
        with trace.open("w") as stream:
            capture(stream)
        subprocess.run(["cargo", "test", "--locked", "-p", "spot-engine", "--release",
                        "python_decisions", "--", "--ignored", "--nocapture"],
                       check=True, env=dict(os.environ, SPOT_TRACE=str(trace)))
