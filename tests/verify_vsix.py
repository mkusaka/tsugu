"""Inspect a built extension without installing it or reading any user data."""
import argparse
import json
from pathlib import Path
import re
import tempfile
from xml.etree import ElementTree
from zipfile import ZipFile

EXPECTED = {
    "[Content_Types].xml", "extension.vsixmanifest", "extension/LICENSE.txt",
    "extension/package.json", "extension/readme.md",
    "extension/out/client.js", "extension/out/extension.js",
}


def verify_metadata(raw, source):
    ns = {"": "http://schemas.microsoft.com/developer/vsx-schema/2011"}
    manifest = ElementTree.fromstring(raw)
    identities = manifest.findall("Metadata/Identity", ns)
    expected = {"Id": source["name"], "Publisher": source["publisher"], "Version": source["version"]}
    if len(identities) != 1 or any(identities[0].get(k) != v for k, v in expected.items()):
        raise ValueError("VSIX identity mismatch")
    engines = manifest.findall("Metadata/Properties/Property[@Id='Microsoft.VisualStudio.Code.Engine']", ns)
    if [engine.get("Value") for engine in engines] != [source["engines"]["vscode"]]:
        raise ValueError("VSIX engine mismatch")
    assets = manifest.findall("Assets/Asset[@Type='Microsoft.VisualStudio.Code.Manifest']", ns)
    if [asset.get("Path") for asset in assets] != ["extension/package.json"]:
        raise ValueError("VSIX manifest path mismatch")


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
        extension = root / "frontends/vscode"
        # Include activation events, commands and machine-only settings.
        source = (extension / "package.json").read_bytes()
        if package.read("extension/package.json") != source:
            raise ValueError("extension manifest mismatch")
        verify_metadata(package.read("extension.vsixmanifest"), json.loads(source))
        for name in ("README.md", "out/client.js", "out/extension.js"):
            if package.read("extension/" + name.lower()) != (extension / name).read_bytes():
                raise ValueError("extension does not match the local build")


def self_test(path):
    """Check that real package edits are rejected without modifying the original."""
    with ZipFile(path) as package:
        files = {name: package.read(name) for name in package.namelist()}
    xml = files["extension.vsixmanifest"]
    manifest = files["extension/package.json"]
    edits = [
        ("extension/package.json", manifest.replace(b'"machine"', b'"window"', 1)),
        ("extension.vsixmanifest", xml.replace(b'Publisher="', b'Publisher="other-', 1)),
        ("extension.vsixmanifest", xml.replace(b'.Code.Engine"', b'.Code.MissingEngine"', 1)),
        ("extension.vsixmanifest", xml.replace(b'Path="extension/package.json"', b'Path="other"', 1)),
        ("extension/readme.md", b"stale"),
        ("extension/out/client.js", b"stale"),
        ("extension/LICENSE.txt", None),
        ("extension/unexpected.js", b""),
    ]
    with tempfile.TemporaryDirectory() as directory:
        changed = Path(directory) / "changed.vsix"
        for target, replacement in edits:
            if target in files and replacement == files[target]:
                raise AssertionError("package control did not change the fixture")
            with ZipFile(changed, "w") as out:
                for name, data in {**files, target: replacement}.items():
                    if data is not None:
                        out.writestr(name, data)
            try:
                verify(changed)
            except ValueError:
                continue
            raise AssertionError(f"accepted modified {target}")
    print(f"Rejected {len(edits)} altered VSIX packages.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("path", nargs="?", default="target/tsugu-tab.vsix")
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    verify(args.path)
    print("VSIX file list, metadata, license, README and bundled modules verified.")
    if args.self_test:
        self_test(args.path)
