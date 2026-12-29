#!/usr/bin/env python3
"""Manual release-CI prep only. Does not install, publish, or edit source."""
import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import shutil
import subprocess
import tarfile
import tempfile
import urllib.parse
import urllib.request
import zipfile

GO_VERSION = "1.27.5"
GOPLS_VERSION = "v0.24.0"
MODULE = "golang.org/x/tools/gopls"
MODULE_SUM = "h1:nPO/LffYa4sP62Ueuema5PPnZPGaZjGl+vZGvbTek4g="
GOMOD_SUM = "h1:abHXJMs6FnwH1z/R1GrYVo/TBfxyDbSFMCKakBQURg0="
# https://go.dev/dl/?mode=json (publisher metadata; only Linux SDK executed here).
SDK = {
    ("linux", "amd64"): ("go1.27.5.linux-amd64.tar.gz", 70771336, "174b28eaedab04ef98bf14ee72d24122d14f66fcde618c76028b61d9f88fff91"),
    ("windows", "amd64"): ("go1.27.5.windows-amd64.zip", 79174232, "d32fac0b088b92c35df5c230fd5e8a71f3b68c5196c5c53dd349cbcb989e1847"),
    ("darwin", "amd64"): ("go1.27.5.darwin-amd64.tar.gz", 71849432, "830cfc7aa9cac957f03908131bee2a0e0e5d5b22f1596e2b5dcdd8740e1ee597"),
    ("darwin", "arm64"): ("go1.27.5.darwin-arm64.tar.gz", 68324942, "fc3e42ad253316ca380b8c79650e5949a2070035240bcba14020400eef19d2b0"),
}
LABELS = {
    ("linux", "amd64"): "linux-x86_64",
    ("windows", "amd64"): "windows-x86_64",
    ("darwin", "amd64"): "macos-x86_64",
    ("darwin", "arm64"): "macos-aarch64",
}


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


class OfficialGoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        dest = urllib.parse.urlsplit(newurl)
        if dest.scheme != "https" or dest.hostname not in {"go.dev", "dl.google.com"} or dest.username or dest.password or dest.port not in {None, 443}:
            raise RuntimeError("Unexpected SDK redirect")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def sdk(root):
    name, size, sha = SDK["linux", "amd64"]
    archive = root / name
    opener = urllib.request.build_opener(OfficialGoRedirect())
    with opener.open("https://go.dev/dl/" + name, timeout=45) as src, archive.open("xb") as dst:
        count = 0
        while chunk := src.read(1024 * 1024):
            count += len(chunk)
            if count > size:
                raise RuntimeError("SDK exceeds exact archive size")
            dst.write(chunk)
    if count != size or digest(archive) != sha:
        raise RuntimeError("SDK verification failed")
    # Exact publisher archive authenticated before interpreting its members.
    seen = set()
    extracted = 0
    with tarfile.open(archive, "r:gz") as tar:
        for member in tar:
            rel = PurePosixPath(member.name)
            if (not rel.parts or rel.parts[0] != "go" or rel.is_absolute()
                    or ".." in rel.parts or "\\" in member.name
                    or str(rel).casefold() in seen
                    or not (member.isdir() or (member.isfile() and not member.sparse))):
                raise RuntimeError("Unexpected SDK path or type")
            seen.add(str(rel).casefold())
            out = root / rel
            if member.isdir():
                out.mkdir(mode=0o700, parents=True, exist_ok=True)
                continue
            extracted += member.size
            if extracted > 1024**3 or len(seen) > 40000:
                raise RuntimeError("SDK exceeds extraction bounds")
            out.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            with out.open("xb") as f, tar.extractfile(member) as stream:
                shutil.copyfileobj(stream, f)
            out.chmod(0o700 if member.mode & 0o111 else 0o600)
    return root / "go"


def run(go, env, work, *args, timeout=900):
    result = subprocess.run([str(go), *args], env=env, cwd=work, stdout=subprocess.PIPE,
                            check=True, timeout=timeout)
    return result.stdout.decode("utf-8")


def escaped_module(path):
    if any(part in {"", ".", ".."} for part in path.split("/")) or "\\" in path or ":" in path:
        raise RuntimeError("Unexpected module name")
    return "".join("!" + c.lower() if c.isupper() else c for c in path)


def package(binary, info, env, go_root, out, os_name, arch):
    # Normalize go version -m's first line (otherwise private build paths leak).
    lines = info.splitlines()
    if not lines[0].endswith(": go" + GO_VERSION):
        raise RuntimeError("Wrong compiler version")
    lines[0] = binary.name + ": go" + GO_VERSION
    found = False
    settings = {}
    notices = []
    for line in lines[1:]:
        cols = line.split("\t")
        if len(cols) >= 5 and cols[1] in {"mod", "dep"}:
            mod, ver, checksum = cols[2:5]
            if cols[1] == "mod":
                found = mod == MODULE and ver == GOPLS_VERSION and checksum == MODULE_SUM
            if not checksum.startswith("h1:") or not ver.startswith("v") or "/" in ver or "\\" in ver:
                raise RuntimeError("Unexpected unverified or replaced module")
            src = Path(env["GOMODCACHE"]) / (escaped_module(mod) + "@" + ver)
            license_files = sorted(p for p in src.iterdir() if p.is_file() and not p.is_symlink()
                                   and p.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "PATENTS", "NOTICE")))
            if not license_files:
                raise RuntimeError("Missing module license: " + mod)
            for p in license_files:
                if p.stat().st_size > 2 * 1024 * 1024:
                    raise RuntimeError("Oversize license file")
                notices.append((f"licenses/modules/{mod}/{ver}/{p.name}", p.read_bytes()))
        elif len(cols) == 3 and cols[1] == "build" and "=" in cols[2]:
            k, v = cols[2].split("=", 1)
            settings[k] = v
        elif len(cols) >= 2 and cols[1] == "=>":
            raise RuntimeError("Unexpected replaced module")
    if not found or any(settings.get(k) != v for k, v in {
        "GOOS": os_name, "GOARCH": arch, "CGO_ENABLED": "0", "-trimpath": "true",
    }.items()):
        raise RuntimeError("Incorrect binary build metadata")
    for name in ("LICENSE", "PATENTS"):
        p = go_root / name
        notices.append((f"licenses/go/{name}", p.read_bytes()))
    members = [("bin/" + binary.name, binary.read_bytes(), 0o755),
               ("BUILD-INFO.txt", ("\n".join(lines) + "\n").encode(), 0o644)]
    members += [(name, content, 0o644) for name, content in notices]
    # ZIP_STORED avoids variation across zlib implementations. Canonical ordering,
    # timestamp, permissions; containing only binary, build info and notices.
    with zipfile.ZipFile(out, "x", compression=zipfile.ZIP_STORED) as z:
        for name, content, mode in sorted(members):
            zi = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            zi.create_system = 3
            zi.external_attr = (0o100000 | mode) << 16
            z.writestr(zi, content)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="new empty destination directory")
    parser.add_argument("--target", choices=LABELS.values(), help="prepare one target only")
    opts = parser.parse_args()
    if os.uname().sysname != "Linux" or os.uname().machine != "x86_64":
        raise RuntimeError("Use a fresh Linux x86_64 release builder")
    output = opts.output.resolve()
    if output.exists():
        raise RuntimeError("Refusing to overwrite output")
    # No workspace configuration or shared caches enter the trusted build.
    with tempfile.TemporaryDirectory(prefix="rustcode-gopls-") as tmp:
        root = Path(tmp)
        go_root = sdk(root)
        go = go_root / "bin/go"
        env = {"PATH": f"{go_root}/bin:/usr/bin:/bin", "GOROOT": str(go_root),
               "GOENV": "off", "GOWORK": "off", "GOTOOLCHAIN": "local",
               "CGO_ENABLED": "0", "GOPROXY": "https://proxy.golang.org",
               "GOSUMDB": "sum.golang.org", "GOPRIVATE": "", "GONOPROXY": "",
               "GONOSUMDB": "", "GOINSECURE": "", "GOVCS": "*:off", "GOMAXPROCS": "2"}
        for key in ("HOME", "GOCACHE", "GOMODCACHE", "GOPATH", "TMPDIR"):
            p = root / key.lower()
            p.mkdir(mode=0o700)
            env[key] = str(p)
        work = root / "work"
        work.mkdir(mode=0o700)
        stage = root / "assets"
        stage.mkdir(mode=0o700)
        run(go, env, work, "telemetry", "off")
        mod = json.loads(run(go, env, work, "mod", "download", "-json", MODULE + "@" + GOPLS_VERSION))
        if (mod.get("Sum") != MODULE_SUM or mod.get("GoModSum") != GOMOD_SUM):
            raise RuntimeError("Official module checksum mismatch")
        records = []
        for (os_name, arch), label in LABELS.items():
            if opts.target and opts.target != label:
                continue
            target_env = env | {"GOOS": os_name, "GOARCH": arch}
            run(go, target_env, work, "install", "-trimpath", "-buildvcs=false", "-p=2",
                MODULE + "@" + GOPLS_VERSION)
            filename = "gopls.exe" if os_name == "windows" else "gopls"
            path = Path(env["GOPATH"]) / "bin"
            if (os_name, arch) != ("linux", "amd64"):
                path /= os_name + "_" + arch
            binary = path / filename
            info = run(go, env, work, "version", "-m", str(binary))
            asset = stage / f"RustCode-gopls-{GOPLS_VERSION}-go{GO_VERSION}-{label}.zip"
            package(binary, info, env, go_root, asset, os_name, arch)
            records.append({"asset": asset.name, "bytes": asset.stat().st_size,
                            "sha256": digest(asset), "binary_bytes": binary.stat().st_size,
                            "binary_sha256": digest(binary)})
        (stage / "SHA256.json").write_text(json.dumps(records, indent=2) + "\n", encoding="utf-8")
        # Only local delivery, no remote upload.
        shutil.copytree(stage, output)
        print(json.dumps(records, indent=2))


if __name__ == "__main__":
    main()
