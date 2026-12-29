"""Inspect a built extension without installing it or reading any user data."""
import json
import re
import sys
from pathlib import Path
from zipfile import ZipFile

EXPECTED = {
    "[Content_Types].xml", "extension.vsixmanifest", "extension/LICENSE.txt",
    "extension/package.json", "extension/readme.md",
    "extension/out/client.js", "extension/out/extension.js",
}


def verify(path):
    with ZipFile(path) as package:
        if len(package.namelist()) != len(EXPECTED) or set(package.namelist()) != EXPECTED:
            raise ValueError("unexpected extension contents")
        for member in EXPECTED:
            data = package.read(member)
            if re.search(rb"/(home|tmp|workspace|Users)/|gh[pso]_\w{15}|-----BEGIN [^\r\n]*PRIVATE KEY", data):
                raise ValueError("possible local path or credential in packaged extension")
        root = Path(__file__).resolve().parents[1]
        if package.read("extension/LICENSE.txt").strip() != (root / "LICENSE").read_bytes().strip():
            raise ValueError("license mismatch")
        manifest = json.loads(package.read("extension/package.json"))
        source = json.loads((root / "frontends/vscode/package.json").read_bytes())
        for key in ("name", "version", "publisher", "main", "capabilities"):
            if manifest[key] != source[key]:
                raise ValueError("extension manifest mismatch")
        for module in ("client.js", "extension.js"):
            if package.read("extension/out/" + module) != (root / "frontends/vscode/out" / module).read_bytes():
                raise ValueError("extension does not match the local build")


if __name__ == "__main__":
    verify(sys.argv[1] if len(sys.argv) > 1 else "target/tsugu-tab.vsix")
    print("VSIX file list, metadata, license and bundled modules verified.")
