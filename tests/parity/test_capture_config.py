"""Checks that capture_config.py rejects the recipes the Rust parity test rejects."""
import sys
from pathlib import Path

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).parent))
from capture_config import expand, load_recipe  # noqa: E402

assert expand(load_recipe('["a", {"repeat": 3, "of": ["k", {"index": 1}, ","]}]')) == "ak1,k2,k3,"
for bad in ['[{"repeat": -1, "of": []}]', '[{"repeat": 1.5, "of": []}]',
            '[{"repeat": 2, "of": [{"index": 4294967295}]}]', '[{"index": -0}]',
            '[{"repeat": -0, "of": []}]', '[{"repeat": 1, "of": "ab"}]', '"ab"']:
    try:
        expand(load_recipe(bad))
    except SystemExit:
        continue
    sys.exit(f"{bad} expanded")
print("recipes ok")
