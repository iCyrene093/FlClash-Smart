"""Run against unmodified upstream archives, with test-only accessors in a temporary copy."""
from argparse import ArgumentParser
import hashlib
import json
import struct
import os
import sys
from pathlib import Path
import shutil
import subprocess
import tempfile
import zipfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(ROOT))
from scripts.check_upstream import SMART_BASELINE as MI
CORE = "75f4014f32e149732979cf167485820199263400"
MODEL = "23633022a815fb34e510befe1c176ba50af3ced48f08b172454f4cd6b8327788"


def run(*args, **kwargs):
    subprocess.run(args, check=True, **kwargs)


def fetch(path, url):
    if not path.is_file():
        run("curl", "-fsSL", "--retry", "3", "-o", path, url)
    return path.resolve()


def source(cache, work, project, rev):
    name = project.split("/")[1]
    path = fetch(cache / f"{name}-{rev}.zip", f"https://codeload.github.com/{project}/zip/{rev}")
    with zipfile.ZipFile(path) as z:
        if z.comment.decode() != rev or any(not n.startswith(f"{name}-{rev}/") for n in z.namelist()):
            raise ValueError(f"wrong source archive for {project}")
    run("unzip", "-q", path, "-d", work)
    return work / f"{name}-{rev}"


def main():
    ap = ArgumentParser(description=__doc__)
    ap.add_argument("--cache", type=Path, help="trusted local inputs, never modified in place")
    ap.add_argument("--model", type=Path, help="explicitly test a different local model")
    ap.add_argument("--benchmark", action="store_true", help="time normalization and inference after the differential test")
    opts = ap.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp).resolve()
        cache = (opts.cache or work).resolve()
        cache.mkdir(parents=True, exist_ok=True)
        model = (opts.model.resolve() if opts.model else fetch(cache / "Model.bin",
                 "https://github.com/vernesong/mihomo/releases/download/LightGBM-Model/Model.bin"))
        digest = hashlib.sha256(model.read_bytes()).hexdigest()
        print("GoKernelSmart", MI, "Concord", CORE, "Model SHA-256", digest, flush=True)
        if not opts.model and digest != MODEL:
            raise ValueError("Model.bin changed. Supply --model to explicitly compare a new revision.")
        mi = source(cache, work, "iCyrene093/GoKernelSmart", MI)
        core = source(cache, work, "concord-net/concord", CORE)
        env = dict(os.environ, TZ="UTC", SMART_COMMIT=MI, SMART_SOURCE=str(mi),
                   PARITY_DIR=str(work), PARITY_MODEL=str(model))
        run("bash", ROOT / "scripts/prepare_concord.sh", core, env=env)
        for src, dst in [("lightgbm.go", "component/smart/lightgbm/parity.go"),
                         ("smart.go", "component/smart/parity.go"),
                         ("rates.go", "tunnel/statistic/parity.go"),
                         ("retry.go", "tunnel/parity_retry.go"),
                         ("parity_test.go", "adapter/outboundgroup/parity_test.go")]:
            shutil.copyfile(HERE / src, mi / dst)
        run("go", "test", "-count=1", "-run", "^TestConcordParity$", "./adapter/outboundgroup", cwd=mi, env=env)
        run("cargo", "test", "--locked", "-p", "concord-group", "--lib", "against_mihomo",
            "--", "--ignored", "--nocapture", env=env, cwd=core)

        if opts.benchmark:
            with (work / "cases").open(encoding="utf-8") as src, (work / "inputs.bin").open("wb") as dst:
                for row in map(json.loads, src):
                    if row[0] == "model":
                        dst.write(struct.pack("<32d", *row[5]))
            shutil.copyfile(HERE / "benchmark.go", mi / "component/smart/lightgbm/benchmark_test.go")
            run("go", "test", "-count=1", "-v", "-run", "^TestConcordBenchmark$",
                "./component/smart/lightgbm", cwd=mi, env=env)
            binary = work / ("bench.exe" if os.name == "nt" else "bench")
            run("rustc", "--edition=2024", "-O", HERE / "benchmark.rs", "-o", binary)
            run(binary, cwd=work, env=env)


if __name__ == "__main__":
    main()
