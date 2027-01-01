"""Linux CI leak checks. Run from the repository root with stable Cargo, GCC and mold.

Replay fixed inputs through the five libFuzzer entry points. This is separate
from coverage-guided ASan fuzzing. GCC's standalone LeakSanitizer interposes
on system allocations only in the test processes, never in Cargo or rustc.
"""
import os
from pathlib import Path
import subprocess
from struct import pack
import tempfile


def sanitizer(root):
    library = subprocess.check_output(
        ["gcc", "-print-file-name=liblsan.so"], text=True
    ).strip()
    if not Path(library).is_file():
        raise RuntimeError("GCC LeakSanitizer runtime missing")
    env = dict(os.environ, LD_PRELOAD=library,
               LSAN_OPTIONS="detect_leaks=1:leak_check_at_exit=1:exitcode=72")
    # An unavailable runtime or restricted process inspection must never
    # count as a clean run. Check both the report and the exit status.
    probe = root / "probe"
    subprocess.run(["rustc", "-C", "link-arg=-fuse-ld=mold", "-", "-o", probe],
                   input="""
fn main() {
    let allocation = vec![1u8; 12345];
    if std::env::args().len() > 1 { std::mem::forget(allocation); }
}
""", text=True, check=True)
    subprocess.run(["./probe"], cwd=root, env=env, check=True)
    fault = subprocess.run(["./probe", "leak"], cwd=root, env=env, capture_output=True)
    if fault.returncode != 72 or b"LeakSanitizer: detected memory leaks" not in fault.stderr:
        raise RuntimeError("LeakSanitizer missed the intentional leak")
    print("LeakSanitizer clean and intentional-leak controls passed.", flush=True)
    return env


def seeds():
    gguf = pack("<4sIQQ", b"GGUF", 3, 1, 1)
    gguf += pack("<Q17sII", 17, b"general.alignment", 4, 32)
    gguf += pack("<Q1sIQIQ", 1, b"w", 1, 1, 0, 0)
    gguf = gguf.ljust(96, b"\0") + bytes(4)
    header = b'{"model.norm.weight":{"dtype":"F32","shape":[1],"data_offsets":[0,4]}}'.ljust(72)
    tensor = pack("<Q", len(header)) + header + bytes(4)
    events = [b"nihogno \n\x00KaKu \n\x01nihongo \n", bytes(range(256)) * 8]
    dictionary = [b"TSGD\x01", b"TSGD\x02\x01\0\0\0\0\0"]
    for cluster in ["👩🏽‍💻", "🇯🇵", "か\u3099", "1️⃣", "\u0600\u0600a", "✈️"]:
        events.append(f"前{cluster}後\x07\x05{cluster} \x0e\x0c\n".encode())
        dictionary.append(f"かな /{cluster}/仮名/\n{cluster}\t0\t0\t1\t字\n".encode())
    edits = ["ほんをかいたい\0ほんをかいたいする".encode(), "か\0か\u3099".encode(),
             "a\u0600b\0a\u0600bc".encode(), b"src/lib.rs\0src/lib.rs:42", b"a" * 513]
    yield "input", {"events": events, "dictionary": dictionary, "edits": edits}
    yield "inference", {"gguf": [gguf, gguf.ljust(65528, b"\0")],
                        "safetensors": [tensor, tensor.ljust(65528, b"\0")]}


def replay(root, env):
    for crate, targets in seeds():
        subprocess.run(["cargo", "build", "--quiet", "--locked", "--bins", "--manifest-path",
                        f"crates/tsugu-{crate}/fuzz/Cargo.toml", "--target-dir", root],
                       check=True)
        for target, inputs in targets.items():
            # Passing individual files, rather than a corpus directory, runs
            # the same cases even without LLVM sanitizer coverage counters.
            paths = []
            for data in inputs:
                for case in [data, data[:len(data) // 2], b"\xff" + data[1:]]:
                    path = root / f"{target}-{len(paths)}"
                    path.write_bytes(case)
                    paths.append(path.name)
            subprocess.run([f"./debug/{target}", "-runs=10", "-detect_leaks=1",
                            "-seed=20261230", *paths], env=env, cwd=root, check=True,
                           timeout=90)
            print(f"{target}: replayed {len(paths)} cases ten times.", flush=True)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="tsugu-lsan-") as directory:
        work = Path(directory)
        replay(work, sanitizer(work))
