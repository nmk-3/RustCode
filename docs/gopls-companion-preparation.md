# RustCode gopls release companion feasibility (read-only release preparation)

This is a **private build recipe and evidence**, not a published asset and not an active installer offers entry.

## Lock official inputs

- gopls **v0.24.0**, documented stable release: https://go.dev/gopls/release/v0.24.0
- Go module official proxy: https://proxy.golang.org/golang.org/x/tools/gopls/@v/v0.24.0.mod
- Official checksum database: https://sum.golang.org/lookup/golang.org/x/tools/gopls@v0.24.0
- Module origin 1f9922d1dcc5836d5c5bcb552c8fed230f885372; module zip h1:nPO/LffYa4sP62Ueuema5PPnZPGaZjGl+vZGvbTek4g=; go.mod h1:abHXJMs6FnwH1z/R1GrYVo/TBfxyDbSFMCKakBQURg0=.
- Go 1.27.5 official download JSON https://go.dev/dl/?mode=json and https://go.dev/dl/go1.27.5.linux-amd64.tar.gz; minimum Go version from gopls module go.mod is 1.27.0.

| SDK asset | bytes | SHA-256 (official Go downloads metadata) |
|---|---:|---|
| go1.27.5.linux-amd64.tar.gz | 70771336 | 174b28eaedab04ef98bf14ee72d24122d14f66fcde618c76028b61d9f88fff91 |
| go1.27.5.windows-amd64.zip | 79174232 | d32fac0b088b92c35df5c230fd5e8a71f3b68c5196c5c53dd349cbcb989e1847 |
| go1.27.5.darwin-amd64.tar.gz | 71849432 | 830cfc7aa9cac957f03908131bee2a0e0e5d5b22f1596e2b5dcdd8740e1ee597 |
| go1.27.5.darwin-arm64.tar.gz | 68324942 | fc3e42ad253316ca380b8c79650e5949a2070035240bcba14020400eef19d2b0 |

The Linux archive was fetched through only HTTPS go.dev / dl.google.com, verified byte count/hash before extraction, no links/special members, and extracted safely to a fresh owner-private path. 244,595,927 regular-file bytes, 17,391 entries (files and directories). Other SDK pins are publisher metadata, not execution tests.

## Reproducible CI build and gate

1. Fresh owner-private Linux build environment with no repository/workspace configuration; extract the verified official Linux SDK inside staging. `acquire-go.py` is the actual Linux fixture script. No system Go installation, shell profile changes, or elevation.
2. Start environment from empty (`env -i`), allow only pinned private GOROOT, HOME, GOPATH, GOBIN, GOMODCACHE, GOCACHE, TMPDIR and system PATH. Disable GOENV, GOWORK, GOTOOLCHAIN downloads, CGO, alternative proxies, private module bypasses and VCS fallback. Use only GOPROXY=https://proxy.golang.org, GOSUMDB=sum.golang.org; GOINSECURE, GONOPROXY, GONOSUMDB, GOPRIVATE empty and GOVCS=*:off. Limit GOMAXPROCS and compiler -p to 2. This exact setup is in `build-private.sh`.
3. `./build-private.sh mod download -json golang.org/x/tools/gopls@v0.24.0`; reject if module Sum or GoModSum differs from above independent official pin.
4. `./build-private.sh install -trimpath -buildvcs=false -p=2 golang.org/x/tools/gopls@v0.24.0` (Linux amd64). Cross-target recipe: `GOOS=windows GOARCH=amd64 GOPLS_GOBIN="" ./build-private.sh install -trimpath -buildvcs=false -p=2 golang.org/x/tools/gopls@v0.24.0`; repeat darwin/amd64 and darwin/arm64. Cross output appears in the private GOPATH/bin/<GOOS>_<GOARCH>/.
5. For each actual artifact, `go version -m /absolute/path/to/gopls[.exe]` verifies exact main module/hash, dependency graph/hashes, GOOS, GOARCH, CGO_ENABLED=0, trimpath=true and Go version. Record SHA-256, bytes, build-info; verify clean deterministic rebuild byte equality before publication. Include Go SDK LICENSE/PATENTS and all linked module LICENSE/COPYING/NOTICE/PATENTS files (license provenance should be derived from each target's build info; Linux dependencies already inspected). Core Go SDK files and gopls are BSD-3-Clause upstream, individual dependencies have separate terms.
6. Native LSP test under isolated profile with matching target's private Go runtime, synthetic workspace, no external network: initialize/didOpen/hover/shutdown/exit0. Linux actual result in smoke-gopls.py; cross compilation alone is NOT Windows/macOS execution validation. Actual minimum Windows/macOS compatibility needs VM smoke.
7. Future release CI must publish exact companion archive(s) under a real RustCode release and lock their publisher-controlled names, byte counts and SHA-256 in a reviewed provider table. No active offer pointing to a nonexistent URL. The Go SDK is a separate shared managed runtime: install if missing and supported; all installed SDK content/ranges must be pinned, preserve bin/pkg/src/lib, no global PATH modifications. Supply private GOROOT and private SDK bin on validated absolute PATH to gopls; preserve user-managed Go toolchain fallback and workspace trust. Go project dependencies may legitimately use network under existing trust controls; onboarding must not compile arbitrary workspace code.

## Current result

Linux binary: 44,083,618 bytes; SHA-256 a993218ecff40982cce2b4a737ba3ccfdb3df862cc4ad1cba5a0c1880173580e. Build info in linux-build-info.txt. Native LSP initialize 24 capabilities (Go1.27.5, gopls v0.24.0 exact module hash), actual hover for println() succeeded, shutdown/exit0. Cross compilation succeeded on all four targets. Linux binary is the only target actually launched. The checked-in preparation script `python3 scripts/lsp/build_gopls_companion.py /absolute/new/private-output` provides the equivalent clean Linux release-builder workflow (no upload); the isolated proof separately exercised the download, exact sumdb build, build-info verification, all four binary packages, and ZIP CRC and exact binary payload comparisons. Linux/Windows packaging repeated byte-identically using the same binaries.

Client-side compilation would additionally require multi-minute build, dependency downloads, bounded scratch storage, process-tree cancellation and cross-platform Go toolchain verification. Prefer companion release CI; do not pass this experimental binary to users as an installable official artifact.

## Private build evidence (not publisher-controlled release asset metadata)

| Target | Raw bytes | Raw SHA-256 | ZIP bytes | ZIP SHA-256 |
|---|---:|---|---:|---|
| linux-x86_64 | 44083618 | a993218ecff40982cce2b4a737ba3ccfdb3df862cc4ad1cba5a0c1880173580e | 44159433 | 8e9efa75abaa785700b710496653ffb27c550b150c5e8fcc8754bf9c308a623e |
| windows-x86_64 | 44731904 | fc2b25381f305e5c19e1d2cf30729c3d90a923f50d2a07d923244f555b037f97 | 44807733 | 46b57643211c31d949570abe22dd15ea159744013338c876d9da35e793785ba0 |
| macos-x86_64 | 45265856 | 2269473eb42295e9437bed88b97b870ecb87ff49747579b631ce0812fe896a29 | 45341672 | 533eadedfe821fe00e219d2fb3f51131fb40fe411480bcfec93d9e1035a3b7ef |
| macos-aarch64 | 42424546 | 41c2f38f2136023fb90560c05d100ad51ce72d64ebe7bb0b58af50c5510363f9 | 42500364 | ef245c996e94ea692e069df4ca88ff47060792d8f8d9755358939478375a80c1 |

ZIP names are `RustCode-gopls-v0.24.0-go1.27.5-<target>.zip`. These local hashes are evidence only, not installation pins. Run a fresh release-builder reproducibility test and publish assets before activating any corresponding downloader.
