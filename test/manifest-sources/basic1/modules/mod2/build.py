import shutil
import subprocess
import sys
from pathlib import Path

current = Path(__file__).resolve().parent
target_dir = current / "target"
target = "wasm32-unknown-unknown"

subprocess.run(
    [
        "cargo", "build",
        "--release",
        "--target", target,
        "--target-dir", target_dir,
        "--manifest-path", current / "Cargo.toml",
    ],
    check=True,
)

shutil.copyfile(target_dir / target / "release" / "mod2.wasm", current / "module.wasm")

sys.exit(0)
