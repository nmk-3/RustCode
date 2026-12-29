# rx-lsp 1.0.0

A lightweight, standalone Language Server Protocol (LSP) server written in Rust. It uses its own lexer and declaration analysis to provide code navigation and regular-expression syntax checks for 18 languages and formats in a single process. It does not launch external language servers or language runtimes, execute source code or regular expressions, or communicate over the network. It is not a replacement for a compiler or type checker.

## Code intelligence (development version)

- Document symbols, go to definition and type definition, implementation candidates, references, and document highlights.
- Rename, with conservative refusal when references are ambiguous, indexing is incomplete, or files have changed.
- Completion, hover, signature help, folding ranges, selection ranges, and bracket diagnostics.
- Background indexing of supported workspace files, prioritizing the contents of open buffers. Indexing skips dependency and build directories and symbolic links and enforces file, size, depth, and index limits.
- Existing regex diagnostics and hover are available independently with `--regex-only`.

### Supported languages and formats

| Language or format | Code analysis focus | Rename support |
| --- | --- | --- |
| Rust, Go, Swift, Kotlin | Declarations, local scopes, type and member candidates, block structure | Statically identifiable references |
| C, C++, Java, C# | Declarations, functions, type and member candidates, scopes | Statically identifiable references; same-name overloads may be renamed together |
| Python, JavaScript, TypeScript (including JSX/TSX), PHP, Ruby, Bash, Lua | Declarations, local scopes, functions, static reference candidates | Refuses dynamic names and uncertain scopes |
| HTML | Elements, explicit anchors, relative links, and supported embedded code | Supported embedded code only; anchor rename is not supported |
| CSS | Selectors, variables, and structure | Refuses when effects on the DOM or other files cannot be established |
| JSON | Key outline, folding, and structure | Not supported; duplicate-key diagnostics and full JSON Schema semantics are also outside the scope |

Definition, references, completion, hover, and signature help vary by language and construct. The server may suggest incorrect references; editors should verify the proposed changes and current buffer state before applying a rename.

## Getting started

This repository distributes source code. Building requires a stable Rust toolchain and Cargo. Language runtimes, external LSP servers, Python, and Neovim are not required to run rx-lsp.

```sh
cargo build --locked --release
```

Check the executable on Linux or macOS:

```sh
target/release/rx-lsp --version
```

On Windows (PowerShell):

```powershell
.\target\release\rx-lsp.exe --version
```

To install it on your PATH:

```sh
cargo install --locked --path .
rx-lsp --version
```

The server uses the `--stdio` argument and defaults to standard input/output if no argument is provided. To use only regular-expression checks alongside an existing language server, pass `--stdio --regex-only`.

### Platform verification

| Platform | Native development verification |
| --- | --- |
| Linux x86-64 | Runtime, 18-format stdio tests, Rust tests, Clippy |
| macOS Apple Silicon | Runtime, 18-format stdio tests, Rust tests, Clippy |
| Windows x86-64 | This integrated version has not been tested natively |
| macOS Intel | This integrated version has not been tested natively |
| Linux ARM64 | This integrated version has not been tested natively |

The Linux and macOS development tests used a temporary lockfile containing locally cached versions of some unused derive-related dependencies. The original `Cargo.lock` is preserved in this repository. Builds and CI with the original lockfile still need verification. The minimum supported Rust version is not yet established.

### Editor configuration

[editors/rx-lsp.json](editors/rx-lsp.json) is an example integration configuration. Set `command` to `rx-lsp` if installed on your PATH, or to the absolute path of your executable, with `args` set to `["--stdio"]`. Adapt the configuration to your editor.

- Use the `languages` and `aliases` entries to identify supported languages. For JSX/TSX, send the original language ID (such as `javascriptreact` or `typescriptreact`) in `didOpen`.
- Keep diagnostics separate by server and URI, and combine diagnostics from multiple LSP servers in the editor.
- For Neovim 0.11 or later, load [editors/neovim.lua](editors/neovim.lua). Put the executable on your PATH or set `cmd` to its absolute path.

For example, Python's `re.compile(r"[abc")` produces a diagnostic that disappears after changing it to `re.compile(r"[abc]")`. Hovering over JavaScript's `/\d+/gi` shows information about escapes and flags.

## Regular-expression coverage

| Language or format | Examples and scope |
| --- | --- |
| Rust | `Regex::new(r"\d+")`; uses the regex-syntax AST parser |
| Python | `re.compile`, `re.search`, `re.sub`; named groups, backreferences, verbose mode |
| JavaScript | `/foo/gi`, `new RegExp("foo", "gi")`; duplicate flags and Unicode sets |
| TypeScript | JavaScript regex syntax, including expressions inside JSX/TSX |
| C | Second argument of `regcomp`; identifies POSIX BRE or ERE from known options |
| C++ | `std::regex re(R"([a-z]+)")`, `std::wregex`; default ECMAScript, basic, extended, and other supported modes |
| Go | `regexp.MustCompile`, `regexp.MatchString`; lookaround, backreference, and repetition-limit checks |
| Java | `Pattern.compile`, `String.matches`, `replaceAll`; nested character classes |
| C# | `new Regex`, `Regex.IsMatch`, `GeneratedRegex`; also recognizes verbatim strings |
| PHP | `preg_match`, `preg_replace`; PCRE delimiters and modifiers |
| Ruby | Slash literals, `%r{...}`, `Regexp.new`, `Regexp.compile` |
| Swift | Regex literals, `Regex`, `NSRegularExpression(pattern:)` |
| Kotlin | `Regex`, `.toRegex()`; JVM regex syntax |
| Bash | Right-hand side of `[[ $x =~ ^[a-z]+$ ]]` without quoting or variable expansion |
| Lua | `string.match`, `s:gsub`; Lua-specific `%b`, `%f`, and capture references |
| HTML | Unicode sets in `<input pattern="...">` and JavaScript script elements |
| CSS | `@-moz-document regexp("...")` and explicit `/* regex */ "..."` annotations; ordinary declaration values are excluded |
| JSON | JSON Schema `pattern` values and `patternProperties` keys; partial JSONC/JSON5 support |

The `regex` and `regexp` language IDs treat each line as an independent, delimiter-free expression for common syntax checks.

## Accuracy and limitations

- Regex checks primarily target static, single-line literals. Dynamically constructed patterns, flags split across lines, or aliased imports may be missed.
- Syntax validation is partial. Rust does not perform semantic checks after AST parsing. Other languages use lightweight checks for brackets, character classes, quantifiers, and similar constructs. Language- and version-specific extensions, Unicode names, and fixed-length lookbehind restrictions are not fully validated.
- Host-language type information is not used. Same-named Java methods, JavaScript division, incomplete expressions, unusual string escapes, and deeply nested constructs may cause false positives or missed issues. JSON checks matching keys without requiring an explicit schema declaration and tracks container context up to 32 levels.
- The server supports stdio, UTF-16 positions, incremental and full-text synchronization, diagnostic notifications, and hover. It retains open documents, diagnostics, lexer state, code analysis results, and a workspace declaration index. Closing documents releases their buffers; the index is updated from disk when needed.

### Code analysis

Code analysis is heuristic and does not fully track type information, build configuration, or dependency libraries. Complex generics, macros, conditional compilation, dynamic scope, and naming collisions may be missed. External SDK and package type checking, complete type inference, fully specification-compliant diagnostics, and compiler-grade automated refactoring are not supported.

### Resource limits

| Resource | Limit |
| --- | --- |
| Regex expression | 64 KiB; first diagnostic per expression, 100 per document; hover displays up to 256 characters |
| Incoming message and single document | 32 MiB each |
| Open documents | 256; 64 MiB combined raw text |
| URI | 16 KiB |
| Code analysis | 1 MiB per file; deferred until requested for files over 256 KiB |
| Workspace declaration index | 20,000 files, 64 MiB raw source, 250,000 declarations/metadata entries, 32 levels of depth, 32 MiB URI payload |
| Document outline | 10,000 items, 64 hierarchy levels |
| Completion, workspace symbols | 300 and 500 items, respectively |
| References and rename | 10,000 candidates |
| Folding ranges | 10,000 |
| Selection ranges | 64 positions, 64 parent levels |

The server avoids stale index results where possible and refuses workspace-wide renames when index completeness cannot be established. These are input and count limits, not a cap on total physical memory usage.

## Development and verification

Run the following commands in the project root:

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo build --locked --release
```

Optional Python and Neovim tests (Linux/macOS examples):

```sh
python3 scripts/benchmark.py target/release/rx-lsp
python3 scripts/code_smoke.py target/release/rx-lsp
PATH="$PWD/target/release:$PATH" nvim --headless -u NONE -l tests/neovim.lua
```

The [benchmark script](scripts/benchmark.py) first tests diagnostics, hover, edits, and document closure across 18 formats. It then repeats each language sample to 10,000 lines and alternately inserts and removes a space or newline in the middle of the document, 60 times per test. Timing is the median from notification to diagnostic response; peak RSS is process-level on Linux. Pass `--smoke-only` before the executable path to run only the communication tests.

The [packaging helper](scripts/package.py) assembles distribution archives after five target builds are available. Validate the target platforms and include the necessary dependency, toolchain, and project license notices before distributing binaries. This repository does not automatically publish releases.

## License and dependencies

rx-lsp is licensed under the [MIT License](LICENSE). Its direct dependencies are `serde_json` and `regex-syntax` (both available under MIT or Apache-2.0). Dependency versions are pinned in `Cargo.lock`. Dependency source code and build artifacts are not bundled in this repository. Check the relevant dependency and toolchain notices before distributing binaries.
