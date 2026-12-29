# Re-export the canonical CI-discovered test suite from tools/capture/tests/test_d3d9_geom.py
# so running unittest discovery on either tools/capture/tests or tools/capture/d3d9_geom/tests works.
from __future__ import annotations

import importlib.util
import unittest
from pathlib import Path

_CANONICAL = Path(__file__).resolve().parents[2] / "tests" / "test_d3d9_geom.py"
_SPEC = importlib.util.spec_from_file_location("_d3d9_geom_canonical_tests", _CANONICAL)
assert _SPEC is not None and _SPEC.loader is not None
_MOD = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(_MOD)

AnalyzeGeomTests = _MOD.AnalyzeGeomTests
CleanRoomComplianceTests = _MOD.CleanRoomComplianceTests
RuntimeExclusionHarnessTests = _MOD.RuntimeExclusionHarnessTests
SynthSptTests = _MOD.SynthSptTests

if __name__ == "__main__":
    unittest.main()
