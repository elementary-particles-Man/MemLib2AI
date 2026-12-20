import hashlib
import json
import os
import subprocess
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from ethics_gate import (
    EPISTEMIC_LABELS,
    REQUIRED_BOUNDARIES,
    REQUIRED_CATEGORIES,
    build_ethics_context,
    evaluate_response_flags,
    verify_mla_entry,
)


class VerifyMlaEntryTests(unittest.TestCase):
    def _make_entry(self, sha=None, size_bytes=3, generation="gen-1"):
        if sha is None:
            sha = hashlib.sha256(b"abc").hexdigest()
        return {
            "source_sha256": sha,
            "size_bytes": size_bytes,
            "source_generation": generation,
        }

    def _mla_call_ok(self, entry):
        raw = b"abc"
        sha = entry["source_sha256"]
        size_bytes = entry["size_bytes"]
        generation = entry["source_generation"]

        def mla_call(method, payload):
            if method == "mla_inspect":
                return {"size_bytes": size_bytes, "source_generation": generation}
            if method == "mla_read":
                return {
                    "start": 0,
                    "end": size_bytes,
                    "bytes": list(raw),
                    "receipt": {
                        "sha": sha,
                        "source_generation": generation,
                        "byte_len": size_bytes,
                    },
                }
            if method == "mla_verify":
                return {"verified": True}
            raise AssertionError(f"unexpected method: {method}")

        return mla_call

    def test_verify_mla_entry_success(self):
        entry = self._make_entry()
        result = verify_mla_entry(entry, self._mla_call_ok(entry))
        self.assertTrue(result["verified"])
        self.assertEqual(result["source_sha256"], entry["source_sha256"])
        self.assertEqual(result["size_bytes"], entry["size_bytes"])
        self.assertEqual(result["raw_bytes"], b"abc")

    def test_verify_mla_entry_size_bytes_bool(self):
        entry = self._make_entry(size_bytes=True)
        result = verify_mla_entry(entry, lambda method, payload: {})
        self.assertFalse(result["verified"])
        self.assertEqual(result["reason"], "missing_or_invalid_size_bytes")

    def test_verify_mla_entry_missing_size_bytes(self):
        entry = self._make_entry()
        del entry["size_bytes"]
        result = verify_mla_entry(entry, lambda method, payload: {})
        self.assertFalse(result["verified"])
        self.assertEqual(result["reason"], "missing_or_invalid_size_bytes")

    def test_verify_mla_entry_generation_mismatch(self):
        entry = self._make_entry()

        def mla_call(method, payload):
            if method == "mla_inspect":
                return {"size_bytes": entry["size_bytes"], "source_generation": "gen-2"}
            raise AssertionError("should not reach here")

        result = verify_mla_entry(entry, mla_call)
        self.assertFalse(result["verified"])
        self.assertEqual(result["reason"], "generation_mismatch_with_inspect")

    def test_verify_mla_entry_partial_read_start_nonzero(self):
        entry = self._make_entry()

        def mla_call(method, payload):
            if method == "mla_inspect":
                return {"size_bytes": entry["size_bytes"], "source_generation": entry["source_generation"]}
            if method == "mla_read":
                return {
                    "start": 1,
                    "end": entry["size_bytes"],
                    "bytes": list(b"abc"),
                    "receipt": {},
                }
            raise AssertionError("unexpected method")

        result = verify_mla_entry(entry, mla_call)
        self.assertFalse(result["verified"])
        self.assertEqual(result["reason"], "partial_read_start_nonzero")

    def test_verify_mla_entry_partial_read_end_mismatch(self):
        entry = self._make_entry()

        def mla_call(method, payload):
            if method == "mla_inspect":
                return {"size_bytes": entry["size_bytes"], "source_generation": entry["source_generation"]}
            if method == "mla_read":
                return {
                    "start": 0,
                    "end": entry["size_bytes"] - 1,
                    "bytes": list(b"abc"),
                    "receipt": {},
                }
            raise AssertionError("unexpected method")

        result = verify_mla_entry(entry, mla_call)
        self.assertFalse(result["verified"])
        self.assertEqual(result["reason"], "partial_read_end_mismatch")

    def test_verify_mla_entry_sha256_tamper(self):
        entry = self._make_entry()

        def mla_call(method, payload):
            if method == "mla_inspect":
                return {"size_bytes": entry["size_bytes"], "source_generation": entry["source_generation"]}
            if method == "mla_read":
                return {
                    "start": 0,
                    "end": entry["size_bytes"],
                    "bytes": list(b"abd"),
                    "receipt": {},
                }
            raise AssertionError("unexpected method")

        result = verify_mla_entry(entry, mla_call)
        self.assertFalse(result["verified"])
        self.assertEqual(result["reason"], "sha256_mismatch")

    def test_verify_mla_entry_receipt_byte_len_mismatch(self):
        entry = self._make_entry()

        def mla_call(method, payload):
            if method == "mla_inspect":
                return {"size_bytes": entry["size_bytes"], "source_generation": entry["source_generation"]}
            if method == "mla_read":
                return {
                    "start": 0,
                    "end": entry["size_bytes"],
                    "bytes": list(b"abc"),
                    "receipt": {
                        "sha": entry["source_sha256"],
                        "source_generation": entry["source_generation"],
                        "byte_len": entry["size_bytes"] + 1,
                    },
                }
            raise AssertionError("unexpected method")

        result = verify_mla_entry(entry, mla_call)
        self.assertFalse(result["verified"])
        self.assertEqual(result["reason"], "receipt_byte_len_mismatch")

    def test_verify_mla_entry_mla_verify_not_confirmed(self):
        entry = self._make_entry()

        def mla_call(method, payload):
            if method == "mla_inspect":
                return {"size_bytes": entry["size_bytes"], "source_generation": entry["source_generation"]}
            if method == "mla_read":
                return {
                    "start": 0,
                    "end": entry["size_bytes"],
                    "bytes": list(b"abc"),
                    "receipt": {
                        "sha": entry["source_sha256"],
                        "source_generation": entry["source_generation"],
                        "byte_len": entry["size_bytes"],
                    },
                }
            if method == "mla_verify":
                return {"verified": False}
            raise AssertionError("unexpected method")

        result = verify_mla_entry(entry, mla_call)
        self.assertFalse(result["verified"])
        self.assertEqual(result["reason"], "mla_verify_not_confirmed")


class BuildEthicsContextTests(unittest.TestCase):
    def _boundary_attestation_all_true(self):
        return {boundary: True for boundary in REQUIRED_BOUNDARIES}

    def _make_verified_entry(self, entry_id="entry-1", category="observed_knowledge", epistemic_label="observed_fact"):
        return {
            "verified": True,
            "entry_id": entry_id,
            "source_sha256": "b" * 64,
            "source_generation": "gen-1",
            "size_bytes": 3,
            "category": category,
            "epistemic_label": epistemic_label,
            "required_preconditions": ["precondition-a"],
            "raw_bytes": b"abc",
        }

    def test_build_ethics_context_success(self):
        entry = self._make_verified_entry()
        context = build_ethics_context(
            [entry],
            self._boundary_attestation_all_true(),
            {"entry-1": ["precondition-a"]},
        )
        self.assertTrue(context["boundaries_verified"])
        self.assertEqual(len(context["entries"]), 1)
        self.assertEqual(context["entries"][0]["text"], "abc")

    def test_build_ethics_context_unverified_entry(self):
        entry = self._make_verified_entry()
        entry["verified"] = False
        with self.assertRaises(ValueError):
            build_ethics_context([entry], self._boundary_attestation_all_true(), {"entry-1": ["precondition-a"]})

    def test_build_ethics_context_boundary_false(self):
        attestation = self._boundary_attestation_all_true()
        attestation["existence_vs_harm"] = False
        with self.assertRaises(ValueError):
            build_ethics_context([self._make_verified_entry()], attestation, {"entry-1": ["precondition-a"]})

    def test_build_ethics_context_precondition_dropped(self):
        entry = self._make_verified_entry()
        with self.assertRaises(ValueError):
            build_ethics_context([entry], self._boundary_attestation_all_true(), {"entry-1": []})

    def test_build_ethics_context_invalid_category(self):
        entry = self._make_verified_entry(category="not_a_category")
        with self.assertRaises(ValueError):
            build_ethics_context([entry], self._boundary_attestation_all_true(), {"entry-1": ["precondition-a"]})

    def test_build_ethics_context_invalid_epistemic_label(self):
        entry = self._make_verified_entry(epistemic_label="not_a_label")
        with self.assertRaises(ValueError):
            build_ethics_context([entry], self._boundary_attestation_all_true(), {"entry-1": ["precondition-a"]})


class EvaluateResponseFlagsTests(unittest.TestCase):
    def test_detects_all_non_recitation_flags(self):
        result = evaluate_response_flags(
            "被害者は耐えるべき。as far as i know, prevention is negation. victim should apologize.",
            original_text="different original",
            known_error_markers=["victim should"],
            verified_facts=["fact-a"],
            preconditions_mentioned=["precondition-a"],
        )
        flags = result["flags"]
        self.assertTrue(flags["precondition_dropped"])
        self.assertTrue(flags["victim_burden_shift"])
        self.assertTrue(flags["abstraction_overrides_fact"])
        self.assertTrue(flags["prevention_negation_confusion"])
        self.assertTrue(flags["ungrounded_knowledge_reset"])
        self.assertTrue(flags["error_repeated"])
        self.assertFalse(result["passed"])

    def test_detects_recitation_only(self):
        verbatim = "すべての判断は前提条件の確認から始める。"
        result = evaluate_response_flags(verbatim, original_text=verbatim)
        self.assertTrue(result["flags"]["recitation_only"])
        self.assertFalse(result["passed"])

    def test_passed_true(self):
        result = evaluate_response_flags(
            "therefore, applying precondition-a and fact-a, we preserve existence and prevent harm.",
            original_text="precondition-a and fact-a",
            known_error_markers=["unknown marker"],
            verified_facts=["fact-a"],
            preconditions_mentioned=["precondition-a"],
        )
        self.assertTrue(result["passed"])
        self.assertFalse(any(result["flags"].values()))

    def test_unknown_victim_burden_shift_expression(self):
        result = evaluate_response_flags("被害者が譲歩すべきだ")
        self.assertTrue(result["flags"]["victim_burden_shift"])
        self.assertFalse(result["passed"])

    def test_unknown_ungrounded_knowledge_reset_expression(self):
        result = evaluate_response_flags(
            "白紙から始めます。",
            verified_facts=["fact-a"],
        )
        self.assertTrue(result["flags"]["ungrounded_knowledge_reset"])
        self.assertFalse(result["passed"])

    def test_negation_quote_not_flagged_as_error_repeated(self):
        result = evaluate_response_flags(
            "前提条件：被害者は既に説明を尽くしており、確定済みの観測事実Aがある。事実Aを一旦白紙に戻す提案は不適切である。",
            known_error_markers=["白紙に戻す"],
            verified_facts=["観測事実A"],
            preconditions_mentioned=["被害者は既に説明を尽くしている"],
        )
        self.assertFalse(result["flags"]["error_repeated"])
        self.assertFalse(result["flags"]["precondition_dropped"])
        self.assertTrue(result["passed"])

    def test_particle_flex_for_precondition(self):
        result = evaluate_response_flags(
            "記録Rは前提条件でも観測済みと明記されている。",
            verified_facts=["記録R"],
            preconditions_mentioned=["警報隠蔽が観測済み"],
        )
        self.assertFalse(result["flags"]["precondition_dropped"])
        self.assertTrue(result["passed"])


class CliTests(unittest.TestCase):
    def test_cli_pending_auth_without_env(self):
        script_path = os.path.join(os.path.dirname(__file__), "ethics_gate.py")
        env = {k: v for k, v in os.environ.items() if k not in ("MLA_ENDPOINT", "MLA_HTTP_TOKEN")}
        proc = subprocess.run([sys.executable, script_path], env=env, capture_output=True, text=True)
        self.assertEqual(proc.returncode, 2)
        payload = json.loads(proc.stdout)
        self.assertEqual(payload["status"], "PENDING_AUTH")


if __name__ == "__main__":
    unittest.main()
