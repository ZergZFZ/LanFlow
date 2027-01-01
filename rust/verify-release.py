#!/usr/bin/env python3
"""Read-only offline check: python -B verify-release.py DIR --version 3.0.0-rc.1."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import struct
import sys
from xml.etree import ElementTree as ET
import zipfile


TARGET = "x86_64-pc-windows-msvc"
EXE = "FlickD.exe"
DOCS = {"LICENSE": "LICENSE", "README.md": "rust/README.md",
        "WINSHUN-NOTICE.txt": "rust/WINSHUN-NOTICE.txt"}
RELEASE_NOTES = "RELEASE-NOTES.md"
INPUTS = set(DOCS.values()) | {
    "native/FlickD.Desktop/Assets/FlickD.ico", "native/FlickD.Desktop/Assets/FlickD.png",
    "rust/Cargo.toml", "rust/Cargo.lock", "rust/build.rs", "rust/package-release.ps1",
    "rust/verify-release.py", "rust/release-tools/Bundle.ps1", "rust/release-tools/Notices.ps1",
}
RESOURCES = {"rust/preview.rc", "rust/release.rc"}
OPTIONAL_INPUTS = RESOURCES | {"rust/app.manifest", "rust/" + RELEASE_NOTES}
SOURCE_TREES = ("rust/src/", "rust/tests/", "rust/examples/")
NOTICE_INPUT = r"rust/release-tools/notices/(?:Reviewed\.json|upstream/[^/]+/[^/]+/LICENSE[^/]*\.txt)"
LICENSE_MEMBER = r"licenses/[^/]+-[0-9a-f]{16}/(?:[^/]+/)*[^/]+\.txt"
INVENTORY_HEADER = ("package_id\tdeclared_license\tdeclared_license_file\tpackage_source\tupstream_repository\t"
                    "reviewed_vcs_revision\tcontext\tincoming_edge_kinds\trole\tfile\tsha256\torigin")
MAX_PAYLOAD = 512 * 1024 * 1024


def require(ok, message):
    if not ok:
        raise ValueError(message)


def safe_name(name):
    # An explicit portable allowlist also rejects ADS, UNC, backslashes,
    # trailing-dot aliases and Win32 device names (including with extensions).
    reserved = r"(?i:CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9])"
    return isinstance(name, str) and all(
        re.fullmatch(r"[A-Za-z0-9_. +()@\-]+", part) and not part.startswith(".")
        and not part.endswith((".", " ")) and not re.fullmatch(reserved, part.split(".")[0].rstrip())
        for part in name.split("/")
    )


def ordinary(path):
    info = path.lstat()
    require(not stat.S_ISLNK(info.st_mode) and
            not getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
            and (stat.S_ISDIR(info.st_mode) or stat.S_ISREG(info.st_mode)),
            f"Not an ordinary file or directory: {path}")
    return info.st_mode


def files_under(root, allowed_dirs, prefix=""):
    require(stat.S_ISDIR(ordinary(root)), f"Expected directory: {root}")
    for item in root.iterdir():
        name = prefix + item.name
        require(safe_name(name), f"Unsafe evidence path: {name!r}")
        if stat.S_ISDIR(ordinary(item)):
            require(name in allowed_dirs, f"Unexpected evidence directory: {name}")
            yield from files_under(item, allowed_dirs, name + "/")
        else:
            yield name


def digest(stream):
    h = hashlib.sha256()
    for block in iter(lambda: stream.read(1024 * 1024), b""):
        h.update(block)
    return h.hexdigest()


def file_hash(path):
    require(stat.S_ISREG(ordinary(path)), f"Expected regular file: {path}")
    with path.open("rb") as stream:
        return digest(stream)


def sidecar(path, name):
    require(stat.S_ISREG(ordinary(path)), f"Expected checksum file: {path}")
    with path.open("rb") as stream:
        data = stream.read(512)
    match = re.fullmatch(rb"([0-9a-f]{64})  " + re.escape(name.encode("ascii")) + rb"\r?\n", data)
    require(match is not None, f"Malformed checksum: {path.name}")
    return match[1].decode("ascii")


def read_evidence(root):
    mandatory = {"source", "source-inputs.json", "build.json"}
    entries = {path.name for path in root.iterdir()}
    require(mandatory <= entries <= mandatory | {"cargo-build.log"}, "Unexpected or missing evidence directory entries")
    if "cargo-build.log" in entries:
        require(stat.S_ISREG(ordinary(root / "cargo-build.log")), "Expected a regular Cargo build log")
    for name in ("source-inputs.json", "build.json"):
        require(stat.S_ISREG(ordinary(root / name)), f"Missing evidence file: {name}")
    manifest = (root / "source-inputs.json").read_bytes()
    rows = json.loads(manifest)
    require(isinstance(rows, list), "Evidence input manifest must be an array")
    hashes, folded = {}, set()
    for row in rows:
        require(isinstance(row, dict) and row.keys() == {"path", "sha256"}, "Malformed evidence input record")
        name, expected = row["path"], row["sha256"]
        require(safe_name(name) and name.casefold() not in folded, f"Unsafe or duplicate evidence input: {name!r}")
        require(isinstance(expected, str) and re.fullmatch(r"[0-9a-f]{64}", expected), f"Bad evidence hash: {name}")
        require(name in INPUTS | OPTIONAL_INPUTS or re.fullmatch(NOTICE_INPUT, name) or
                name.startswith(SOURCE_TREES) and name.endswith(".rs"), f"Unexpected evidence input: {name}")
        hashes[name] = expected
        folded.add(name.casefold())
    require(INPUTS <= hashes.keys() and RESOURCES & hashes.keys() and
            all(any(name.startswith(prefix) for name in hashes) for prefix in SOURCE_TREES),
            "Required evidence inputs are missing")
    source = root / "source"
    allowed_dirs = {name[:i] for name in hashes for i, char in enumerate(name) if char == "/"}
    actual = set(files_under(source, allowed_dirs))
    require(actual == hashes.keys(), f"Evidence file list differs: extra={sorted(actual - hashes.keys())!r}, "
            f"missing={sorted(hashes.keys() - actual)!r}")
    for name, expected in hashes.items():
        require(file_hash(source / name) == expected, f"Evidence SHA-256 mismatch: {name}")
    meta = json.loads((root / "build.json").read_bytes())
    require(isinstance(meta, dict), "build.json must be an object")
    return meta, hashlib.sha256(manifest).hexdigest(), hashes


def inventory_hashes(inventory):
    lines = inventory.decode("utf-8-sig").splitlines()
    require(lines.count(INVENTORY_HEADER) == 1, "Missing or duplicate THIRD-PARTY inventory header")
    hashes = {}
    for line in lines[lines.index(INVENTORY_HEADER) + 1:]:
        if not line:
            continue
        columns = line.split("\t")
        require(len(columns) == 12, "Malformed THIRD-PARTY inventory row")
        package_id, name, expected = columns[0], columns[9], columns[10]
        require(package_id and safe_name(name) and re.fullmatch(LICENSE_MEMBER, name)
                and re.fullmatch(r"[0-9a-f]{64}", expected), "Malformed THIRD-PARTY license path or SHA-256")
        package_hash = hashlib.sha256(package_id.encode("utf-8")).hexdigest()[:16]
        require(name.split("/")[1].endswith("-" + package_hash), f"Wrong THIRD-PARTY package ID for {name}")
        require(name not in hashes, f"Duplicate THIRD-PARTY license row: {name}")
        hashes[name] = expected
    return hashes


def read_zip(archive, source, exe_hash):
    required = set(DOCS) | {EXE, "THIRD-PARTY.txt"}
    seen, folded = set(), set()
    total = 0
    for entry in archive.infolist():
        name = entry.orig_filename
        mode = entry.external_attr >> 16
        require(safe_name(name) and name == entry.filename and name.casefold() not in folded,
                f"Unsafe or duplicate ZIP path: {name!r}")
        require(not entry.is_dir() and not (entry.external_attr & (0x10 | 0x400))
                and stat.S_IFMT(mode) in (0, stat.S_IFREG), f"Non-regular ZIP member: {name}")
        require(name in required or name == RELEASE_NOTES or re.fullmatch(LICENSE_MEMBER, name),
                f"Unexpected ZIP member: {name}")
        total += entry.file_size
        require(0 < entry.file_size and total <= MAX_PAYLOAD, f"Invalid ZIP payload size: {name}")
        seen.add(name)
        folded.add(name.casefold())
    require(required <= seen and any(name.startswith("licenses/") for name in seen), "Required ZIP payload is missing")
    if "rust/" + RELEASE_NOTES in source:
        require(RELEASE_NOTES in seen, "Release notes are missing from the ZIP")
    require(archive.getinfo("THIRD-PARTY.txt").file_size <= 32 * 1024 * 1024, "THIRD-PARTY inventory is too large")
    license_hashes = inventory_hashes(archive.read("THIRD-PARTY.txt"))
    require(license_hashes.keys() == {name for name in seen if name.startswith("licenses/")},
            "THIRD-PARTY inventory differs from ZIP license paths")
    for entry in archive.infolist():
        # ZipExtFile validates CRC when read through EOF, whether or not it has a known hash.
        with archive.open(entry) as stream:
            actual = digest(stream)
        name = entry.filename
        if name == EXE:
            require(actual == exe_hash, "Bundled EXE SHA-256 mismatch")
        elif name in DOCS or name == RELEASE_NOTES:
            source_name = DOCS.get(name, "rust/" + RELEASE_NOTES)
            require(actual == source.get(source_name), f"ZIP document differs from evidence: {name}")
        elif name in license_hashes:
            require(actual == license_hashes[name], f"THIRD-PARTY license SHA-256 mismatch: {name}")
    return archive.read(EXE), len(seen)


class PE:
    def __init__(self, data):
        self.data = data
        header = self.u32(0x3C)
        require(data[:2] == b"MZ" and data[header:header + 4] == b"PE\0\0", "Bad PE signature")
        size, flags = self.unpack("HH", header + 20)
        opt = header + 24
        require(self.u16(header + 4) == 0x8664 and size >= 152 and self.u16(opt) == 0x20B
                and self.u16(opt + 68) == 2 and flags & 2 and not flags & 0x2000,
                "Expected x64 PE32+ Windows GUI EXE (not DLL)")
        self.base = self.unpack("Q", opt + 24)[0]
        n = self.u32(opt + 108)
        require(5 <= n <= (size - 112) // 8, "Invalid PE data directory table")
        self.directories = [self.unpack("II", opt + 112 + 8 * i) for i in range(n)]
        self.sections = [self.unpack("IIII", opt + size + 40 * i + 8) for i in range(self.u16(header + 6))]

    def unpack(self, fmt, offset):
        require(offset >= 0, "Negative PE offset")
        return struct.unpack_from("<" + fmt, self.data, offset)

    def u16(self, offset):
        return self.unpack("H", offset)[0]

    def u32(self, offset):
        return self.unpack("I", offset)[0]

    def at(self, rva, length=1):
        require(rva > 0 and length > 0, "Empty PE RVA")
        for virtual_size, address, size, raw in self.sections:
            delta = rva - address
            if 0 <= delta < max(virtual_size, size) and delta + length <= size:
                require(raw + delta + length <= len(self.data), "PE RVA extends beyond file")
                return raw + delta
        raise ValueError(f"Unmapped PE RVA: {rva:#x}")

    def resources(self):
        rva, size = self.directories[2]
        base = self.at(rva, size)

        def table(relative):
            require(relative + 16 <= size, "Invalid PE resource table")
            count = sum(self.unpack("HH", base + relative + 12))
            require(relative + 16 + count * 8 <= size, "Truncated PE resource table")
            entries = [self.unpack("II", base + relative + 16 + 8 * i) for i in range(count)]
            require(len({key for key, _ in entries}) == count, "Duplicate PE resource entry")
            return dict(entries)

        root = table(0)

        def find(kind):
            if kind not in root:
                return []
            rows = []
            require(root[kind] >> 31, "Invalid PE resource type directory")
            for ident, sub in table(root[kind] & 0x7FFFFFFF).items():
                require(sub >> 31, "Invalid PE resource ID directory")
                for lang, leaf in table(sub & 0x7FFFFFFF).items():
                    require(leaf + 16 <= size, "Invalid PE resource leaf")
                    address, length = self.unpack("II", base + leaf)
                    start = self.at(address, length)
                    rows.append((ident, lang, self.data[start:start + length]))
            return rows

        return find

    def imports(self, index, delayed=False):
        rva, size = self.directories[index] if index < len(self.directories) else (0, 0)
        if rva == size == 0:
            return []
        width = 32 if delayed else 20
        start = self.at(rva, size)
        names = set()
        for offset in range(start, start + size - width + 1, width):
            values = self.unpack("I" * (width // 4), offset)
            if not any(values):
                return sorted(names, key=str.casefold)
            name = values[1] - (0 if values[0] & 1 else self.base) if delayed else values[3]
            pos = self.at(name)
            end = self.data.find(b"\0", pos, pos + 257)
            require(end >= 0 and self.at(name, end - pos + 1) == pos, "Invalid PE DLL import name")
            dll = self.data[pos:end].decode("ascii")
            require(re.fullmatch(r"[A-Za-z0-9_.+\-]+\.dll", dll, re.IGNORECASE), f"Unexpected PE DLL import: {dll!r}")
            names.add(dll)
        raise ValueError("PE import table is missing its terminator")

    def certificate(self):
        offset, size = self.directories[4]  # This directory uses file offset, not RVA.
        if offset == size == 0:
            return {"status": "absent (no embedded Authenticode signature)"}
        require(offset > 0 and offset % 8 == 0 and size >= 8 and offset + size <= len(self.data),
                "Invalid PE certificate table bounds")
        records, end = [], offset + size
        while offset < end:
            length, rev, kind = self.unpack("IHH", offset)
            require(8 <= length <= end - offset, "Invalid PE certificate record")
            records.append({"revision": rev, "type": kind, "length": length})
            offset += (length + 7) & ~7
        require(offset == end, "Invalid PE certificate padding")
        return {"status": "present; signature and trust not verified", "records": records}


def version_info(data, version):
    def aligned(pos):
        return (pos + 3) & ~3

    def block(start, limit):
        size, count, kind = struct.unpack_from("<HHH", data, start)
        end, head = start + size, start + 6
        require(kind in (0, 1) and head < end <= limit, "Malformed PE version resource block")
        stop = next((i for i in range(head, end - 1, 2) if data[i:i + 2] == b"\0\0"), -1)
        require(stop >= 0, "Unterminated PE version key")
        key = data[head:stop].decode("utf-16-le")
        value = aligned(stop + 2)
        tail = value + count * (2 if kind else 1)
        require(not count or tail <= end, f"Truncated PE version value: {key}")
        return key, data[value:tail], aligned(tail), end

    def children(start, end):
        while start + 6 <= end:
            item = block(start, end)
            yield item
            start = aligned(item[3])
        require(not any(data[start:end]), "Unexpected bytes in PE version padding")

    key, fixed, start, end = block(0, len(data))
    require(key == "VS_VERSION_INFO" and len(fixed) == 52 and
            struct.unpack_from("<IIII", fixed) == (0xFEEF04BD, 0x10000, 0x00030000, 0),
            "Expected fixed FileVersion 3.0.0.0")
    tables = []
    for key, _, child, limit in children(start, end):
        if key != "StringFileInfo":
            continue
        for _, _, row, stop in children(child, limit):
            values = {}
            for name, raw, _, _ in children(row, stop):
                require(name not in values, f"Duplicate PE version key: {name}")
                values[name] = raw.decode("utf-16-le").removesuffix("\0")
            tables.append(values)
    for field, expected in {"ProductVersion": version, "FileVersion": "3.0.0.0", "OriginalFilename": EXE}.items():
        actual = [table.get(field) for table in tables]
        require(actual and all(value == expected for value in actual), f"PE {field}: expected {expected!r}, found {actual!r}")


def manifest_info(data):
    root = ET.fromstring(data)
    local = lambda tag: tag.rsplit("}", 1)[-1]
    asm = {"v1": "urn:schemas-microsoft-com:asm.v1", "v3": "urn:schemas-microsoft-com:asm.v3",
           "dpi05": "http://schemas.microsoft.com/SMI/2005/WindowsSettings",
           "dpi16": "http://schemas.microsoft.com/SMI/2016/WindowsSettings"}
    require(root.tag == "{" + asm["v1"] + "}assembly" and root.get("manifestVersion") == "1.0", "Invalid PE manifest root")
    dpi = {}
    settings = "v3:application/v3:windowsSettings/"
    for name, ns in (("dpiAware", "dpi05"), ("dpiAwareness", "dpi16")):
        items = root.findall(settings + ns + ":" + name, asm)
        if len(items) == 1:
            dpi[name] = (items[0].text or "").strip()
    controls = any(item.get("name") == "Microsoft.Windows.Common-Controls"
                   and item.get("version") == "6.0.0.0" and item.get("publicKeyToken", "").lower() == "6595b64144ccf1df"
                   for item in root.findall("v1:dependency/v1:dependentAssembly/v1:assemblyIdentity", asm))
    levels = []
    for element in root.iter():
        name = local(element.tag)
        if name == "requestedExecutionLevel":
            require(element.get("level") == "asInvoker" and element.get("uiAccess", "false") == "false",
                    "PE manifest requests elevation or UIAccess")
            levels.append("asInvoker; no UIAccess")
        require(all(local(k).lower() != "uiaccess" or v == "false" for k, v in element.attrib.items()),
                "PE manifest requests UIAccess")
    require(dpi == {"dpiAware": "true", "dpiAwareness": "PerMonitorV2"} and controls,
            "PE manifest lacks expected DPI declarations or Common Controls v6")
    require(len(levels) <= 1, "Duplicate requestedExecutionLevel in PE manifest")
    return levels[0] if levels else "not explicitly requested (GPUI manifest); no UIAccess"


def verify_pe(binary, version):
    pe = PE(binary)
    find = pe.resources()
    icons = {(i, len(data)) for i, _, data in find(3)}
    groups = find(14)
    require(groups, "PE has no icon group")
    for _, _, data in groups:
        reserved, kind, count = struct.unpack_from("<HHH", data)
        require((reserved, kind) == (0, 1) and count and len(data) == 6 + 14 * count,
                "Malformed PE icon group")
        for i in range(count):
            size, ident = struct.unpack_from("<IH", data, 14 + 14 * i)
            require((ident, size) in icons, "PE icon group references a missing or mismatched icon")
    versions = find(16)
    require(versions, "PE has no version resource")
    for _, _, data in versions:
        version_info(data, version)
    manifests = find(24)
    require(manifests and any(i == 1 for i, _, _ in manifests), "PE has no executable manifest")
    policy = sorted({manifest_info(data) for _, _, data in manifests})
    return {"machine": "x64", "subsystem": "GUI", "icon_groups": len(groups), "product_version": version,
            "file_version": "3.0.0.0", "original_filename": EXE, "manifest_execution_level": policy,
            "certificate_table": pe.certificate(), "import_dlls": pe.imports(1), "delay_import_dlls": pe.imports(13)}


def verify(directory, version):
    # Use abspath without resolving links, then check the existing chain top-down.
    directory = Path(os.path.abspath(directory))
    require(not directory.drive.startswith("\\\\"), "Expected a local release directory, not a UNC/device path")
    for path in (*reversed(directory.parents), directory):
        require(stat.S_ISDIR(ordinary(path)), f"Expected release directory: {path}")
    name = f"FlickD-Rust-{version}-win-x64.zip"
    require({p.name for p in directory.iterdir()} == {name, name + ".sha256", name + ".exe.sha256", "evidence"},
            "Release directory must contain exactly the versioned ZIP, both checksums and evidence/")
    zip_hash = sidecar(directory / (name + ".sha256"), name)
    exe_hash = sidecar(directory / (name + ".exe.sha256"), EXE)
    require(file_hash(directory / name) == zip_hash, "ZIP SHA-256 mismatch")
    evidence = directory / "evidence"
    require(stat.S_ISDIR(ordinary(evidence)), "Expected evidence directory")
    meta, manifest_hash, source = read_evidence(evidence)
    expected = {"schemaVersion": 1, "version": version, "target": TARGET, "zipSha256": zip_hash,
                "exeSha256": exe_hash, "sourceManifestSha256": manifest_hash}
    for key, value in expected.items():
        require(meta.get(key) == value, f"Build evidence mismatch: {key}")
    with zipfile.ZipFile(directory / name) as archive:
        binary, entries = read_zip(archive, source, exe_hash)
    report = verify_pe(binary, version)
    return {"zip": name, "zip_sha256": zip_hash, "exe_sha256": exe_hash,
            "zip_entries_crc_checked": entries, "evidence_inputs_sha256_checked": len(source), "pe": report}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="one local versioned release directory")
    parser.add_argument("--version", required=True, help="expected product version, e.g. 3.0.0-rc.1")
    args = parser.parse_args()
    if not re.fullmatch(r"3\.0\.0(?:-(?:beta|rc)\.[1-9][0-9]*)?", args.version):
        parser.error("expected 3.0.0, 3.0.0-beta.N or 3.0.0-rc.N")
    try:
        print(json.dumps(verify(args.directory, args.version), indent=2))
    except (OSError, ValueError, RuntimeError, struct.error, zipfile.BadZipFile, ET.ParseError) as error:
        print(f"Release verification failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
