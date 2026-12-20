import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import mla_dict_maint


class MlaDictMaintTests(unittest.TestCase):
    def test_extract_and_compute_delta(self):
        sha_a = "a" * 64
        sha_b = "b" * 64
        sha_c = "c" * 64
        dict_text = f"index:\n- {sha_a}\n- {sha_c}\n"
        indexed = mla_dict_maint.extract_indexed_shas(dict_text)
        self.assertEqual(indexed, {sha_a, sha_c})

        live = [
            {"source_sha256": sha_a, "size_bytes": 100, "source_type": "md", "source_generation": "gen-a"},
            {"source_sha256": sha_b, "size_bytes": 200, "source_type": "json", "source_generation": None},
        ]
        delta = mla_dict_maint.compute_dictionary_delta(live, indexed, dict_sha=sha_a)
        self.assertEqual(delta["live_source_count"], 2)
        self.assertEqual(delta["unindexed_count"], 1)
        self.assertEqual(delta["unindexed_entries"][0]["source_sha256"], sha_b)
        self.assertEqual(delta["unindexed_entries"][0]["health"], "FAIL_CLOSED_NO_GEN")
        self.assertEqual(delta["stale_ref_count"], 1)
        self.assertEqual(delta["stale_refs"], [sha_c])
        self.assertEqual(delta["missing_generation_shas"], [sha_b])

        md = mla_dict_maint.render_addendum_markdown(delta)
        self.assertIn(sha_b, md)
        self.assertIn("FAIL_CLOSED_NO_GEN", md)

    def test_run_audit_rejects_partial_read(self):
        sha = "d" * 64

        def fake_call(tool, args):
            if tool == "mla_inspect":
                return {"size_bytes": 10}
            if tool == "mla_read":
                return {"bytes": list(b"short")}
            return {"sources": []}

        with self.assertRaises(RuntimeError):
            mla_dict_maint.run_audit(fake_call, dict_sha=sha)

    def test_enrich_and_register_verify_addendum(self):
        import hashlib

        md_text = "# test addendum\n\nhello\n"
        raw = md_text.encode("utf-8")
        expected_sha = hashlib.sha256(raw).hexdigest()
        gen = f"original:{expected_sha}:{len(raw) * 8}"

        def ok_call(tool, args):
            if tool == "mla_register":
                self.assertEqual(args["expected_sha256"], expected_sha)
                return {"source_sha256": expected_sha, "source_generation": gen}
            if tool == "mla_inspect":
                return {"size_bytes": len(raw), "source_generation": gen}
            if tool == "mla_read":
                return {
                    "start": 0,
                    "end": len(raw),
                    "bytes": list(raw),
                    "receipt": {"sha": expected_sha, "source_generation": gen, "byte_len": len(raw)},
                }
            if tool == "mla_verify":
                return {"verified": True}
            raise AssertionError(f"unexpected tool: {tool}")

        res = mla_dict_maint.register_and_verify_addendum(md_text, ok_call, filename="test-add.md")
        self.assertEqual(res["status"], "REGISTERED_AND_VERIFIED")
        self.assertTrue(res["verified"])
        self.assertEqual(res["source_sha256"], expected_sha)

        delta = {"unindexed_entries": [{"source_sha256": expected_sha, "size_bytes": len(raw)}]}
        mla_dict_maint.enrich_unindexed_titles(delta, ok_call)
        self.assertEqual(delta["unindexed_entries"][0]["title_preview"], "test addendum")

    def test_register_addendum_fails_closed_on_verify_false(self):
        import hashlib

        md_text = "# bad\n"
        raw = md_text.encode("utf-8")
        sha = hashlib.sha256(raw).hexdigest()
        gen = f"original:{sha}:{len(raw) * 8}"

        def bad_call(tool, args):
            if tool == "mla_register":
                return {"source_sha256": sha, "source_generation": gen}
            if tool == "mla_inspect":
                return {"size_bytes": len(raw), "source_generation": gen}
            if tool == "mla_read":
                return {
                    "start": 0,
                    "end": len(raw),
                    "bytes": list(raw),
                    "receipt": {"sha": sha, "source_generation": gen, "byte_len": len(raw)},
                }
            if tool == "mla_verify":
                return {"verified": False}
            raise AssertionError(tool)

        with self.assertRaises(RuntimeError):
            mla_dict_maint.register_and_verify_addendum(md_text, bad_call, filename="bad.md")


if __name__ == "__main__":
    unittest.main()
