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


if __name__ == "__main__":
    unittest.main()
