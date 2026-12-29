//! First-party provisioning of the existing Node-based LSPs. All executable,
//! archive and file paths, offsets, lengths and digests are pinned in source.
//! No npm, shell, install scripts, registry resolution or archive pathname
//! extraction occurs on the user's computer.
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
#[cfg(test)]
use std::io;
use std::path::Path;
use std::sync::{OnceLock, atomic::{AtomicBool, Ordering}};

use flate2::read::{DeflateDecoder, GzDecoder};

use super::{discover::ServerKind, managed::{self,Failure}, process::Program, provision::{
    self, AssetInfo, FilePin, Offer,
}};

const NODE_DIR: &str = "node-runtime-24.24.0";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Codec { TarGzip, Zip }

#[derive(Clone, Copy)]
struct PinnedText {
    assets: &'static str,
    files: &'static str,
    supplements: &'static [Supplement],
}

struct Supplement {
    pin: FilePin,
    data: &'static [u8],
}
// Two published npm tarballs omit their upstream MIT license. Include the
// exact source license text without a runtime network dependency.
const WEB_SUPPLEMENTS: &[Supplement] = &[Supplement {
    pin: FilePin { relative:"node_modules/@vscode/l10n/LICENSE", bytes:1141,
        sha256:"c2cfccb812fe482101a8f04597dfc5a9991a6b2748266c47ac91b6a5aae15383", executable:false },
    data:include_bytes!("node_data/l10n.MIT-LICENSE.txt"),
}];
const BASH_SUPPLEMENTS: &[Supplement] = &[Supplement {
    pin: FilePin { relative:"node_modules/bash-language-server/LICENSE", bytes:1070,
        sha256:"291d324119550df1624f0af60388393fe36b02bc5e61d9a236afab1801b33042", executable:false },
    data:include_bytes!("node_data/bash.MIT-LICENSE.txt"),
}];

macro_rules! data {
    ($name:literal) => { PinnedText {
        assets: include_str!(concat!("node_data/", $name, ".assets.tsv")),
        files: include_str!(concat!("node_data/", $name, ".files.tsv")),
        supplements:&[],
    } };
}

const RUNTIMES: [PinnedText; 4] = [
    data!("linux_x64"), data!("win_x64"), data!("mac_arm64"), data!("mac_x64"),
];

#[derive(Clone, Copy)]
struct Group {
    id: &'static str,
    dir: &'static str,
    kinds: &'static [ServerKind],
    name: &'static str,
    publisher: &'static str,
    version: &'static str,
    release: &'static str,
    data: PinnedText,
}

const GROUPS: [Group; 4] = [
    Group { id:"node-pyright", dir:"node-pyright-1.1.414-r1",
        kinds:&[ServerKind::Python], name:"Pyright", publisher:"Microsoft", version:"1.1.414",
        release:"https://github.com/microsoft/pyright/releases/tag/1.1.414", data:data!("pyright") },
    Group { id:"node-typescript", dir:"node-typescript-6.1.0-r1",
        kinds:&[ServerKind::TypeScript], name:"TypeScript Language Server", publisher:"TypeFox / TypeScript Language Server",
        version:"6.1.0 / TypeScript 6.0.3", release:"https://github.com/typescript-language-server/typescript-language-server/releases/tag/v6.1.0",
        data:data!("typescript") },
    Group { id:"node-web", dir:"node-web-4.10.0-r1",
        kinds:&[ServerKind::Html, ServerKind::Css, ServerKind::Json],
        name:"VS Code HTML / CSS / JSON servers", publisher:"Microsoft / hrsh7th",
        version:"4.10.0 (audited dependencies)", release:"https://github.com/hrsh7th/vscode-langservers-extracted/releases/tag/v4.10.0",
        data:PinnedText{supplements:WEB_SUPPLEMENTS,..data!("web")} },
    Group { id:"node-bash", dir:"node-bash-5.8.1-r1",
        kinds:&[ServerKind::Bash], name:"Bash Language Server", publisher:"bash-lsp",
        version:"5.8.1 (audited dependencies)", release:"https://github.com/bash-lsp/bash-language-server/releases/tag/server-5.8.1",
        data:PinnedText{supplements:BASH_SUPPLEMENTS,..data!("bash")} },
];

fn runtime() -> Option<PinnedText> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") if cfg!(target_env = "gnu") => Some(RUNTIMES[0]),
        ("windows", "x86_64") if cfg!(target_env = "msvc") => Some(RUNTIMES[1]),
        ("macos", "aarch64") => Some(RUNTIMES[2]),
        ("macos", "x86_64") => Some(RUNTIMES[3]),
        _ => None,
    }
}

struct Asset {
    info: AssetInfo,
    codec: Codec,
}

fn checksum(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|x| x.is_ascii_digit() || (b'a'..=b'f').contains(&x))
}

fn parse_assets(data: PinnedText) -> Option<Vec<Asset>> {
    data.assets.lines().map(|line| {
        let [name,url,bytes,sha256,codec]: [&str; 5] = line.split('\t').collect::<Vec<_>>().try_into().ok()?;
        if !checksum(sha256) || name.is_empty() { return None; }
        let codec = match codec { "TarGzip" => Codec::TarGzip, "Zip" => Codec::Zip, _ => return None };
        let bytes = bytes.parse::<u64>().ok()?;
        if bytes == 0 || bytes > 100_000_000 { return None; }
        if !url.starts_with("https://nodejs.org/dist/v24.24.0/")
            && !url.starts_with("https://registry.npmjs.org/") { return None; }
        Some(Asset { info: AssetInfo { name,url,bytes,sha256 }, codec })
    }).collect()
}

struct Entry {
    asset: usize,
    pin: FilePin,
    offset: u64,
    packed: u64,
    stored: bool,
}

fn parse_entries(data: PinnedText, assets: &[Asset]) -> Option<Vec<Entry>> {
    let mut expected = vec![0u64; assets.len()];
    let mut seen = std::collections::BTreeSet::new();
    let mut entries = Vec::new();
    for line in data.files.lines() {
        let [asset,relative,bytes,sha256,executable,offset,packed,stored]: [&str;8] =
            line.split('\t').collect::<Vec<_>>().try_into().ok()?;
        let asset:usize = asset.parse().ok()?;
        let meta = assets.get(asset)?;
        let bytes:u64 = bytes.parse().ok()?;
        let offset:u64 = offset.parse().ok()?;
        let packed:u64 = packed.parse().ok()?;
        let executable = match executable { "0"=>false,"1"=>true,_=>return None };
        let stored = match stored { "0"=>false,"1"=>true,_=>return None };
        if !checksum(sha256) || relative.is_empty() || !seen.insert(relative.to_ascii_lowercase()) {
            return None;
        }
        let bound = match meta.codec {
            Codec::TarGzip if packed==0 && !stored => offset.checked_add(bytes)?,
            Codec::Zip if packed>0 && (!stored || packed==bytes) => offset.checked_add(packed)?,
            _ => return None,
        };
        if offset < expected[asset] || bound > match meta.codec { Codec::Zip => meta.info.bytes, Codec::TarGzip => 300_000_000 } { return None; }
        expected[asset] = bound;
        entries.push(Entry { asset, pin:FilePin { relative,bytes,sha256,executable }, offset,packed,stored });
    }
    if entries.is_empty() || expected.contains(&0) { return None; }
    Some(entries)
}

fn copy_pin(pin: &FilePin) -> FilePin {
    FilePin { relative:pin.relative,bytes:pin.bytes,sha256:pin.sha256,executable:pin.executable }
}

fn group_assets(group: Group) -> Option<Vec<AssetInfo>> {
    let mut assets = parse_assets(runtime()?)?.into_iter().map(|a| a.info).collect::<Vec<_>>();
    assets.extend(parse_assets(group.data)?.into_iter().map(|a| a.info));
    Some(assets)
}

static OFFERS: OnceLock<Vec<Vec<AssetInfo>>> = OnceLock::new();

pub(super) fn offers() -> Vec<Offer> {
    let assets = OFFERS.get_or_init(|| GROUPS.iter().map(|g| group_assets(*g).unwrap_or_default()).collect());
    GROUPS.iter().zip(assets).filter_map(|(g,assets)| {
        if assets.is_empty() { return None; }
        Some(Offer {
            id:g.id,kinds:g.kinds,name:g.name,publisher:g.publisher,version:g.version,
            release_page:g.release,prerequisite:"Includes a private verified Node.js runtime (24.24.0); no system npm or Node.js needed.",
            assets,
        })
    }).collect()
}

fn cancelled(stop: &AtomicBool) -> Result<(), Failure> {
    if stop.load(Ordering::Acquire) { Err(Failure::Cancelled) } else { Ok(()) }
}

fn discard(reader: &mut impl Read, mut bytes: u64, stop: &AtomicBool) -> Result<(), Failure> {
    let mut buffer = [0u8; 32*1024];
    while bytes != 0 {
        cancelled(stop)?;
        let size = bytes.min(buffer.len() as u64) as usize;
        reader.read_exact(&mut buffer[..size]).map_err(|_|Failure::Integrity)?;
        bytes -= size as u64;
    }
    Ok(())
}

fn unpack_tar(mut archive: &File, root: &Path, entries: impl Iterator<Item=Entry>, stop: &AtomicBool) -> Result<(), Failure> {
    archive.seek(SeekFrom::Start(0)).map_err(|_|Failure::Storage)?;
    let mut reader = GzDecoder::new(archive);
    let mut pos = 0;
    for entry in entries {
        discard(&mut reader, entry.offset.checked_sub(pos).ok_or(Failure::Integrity)?, stop)?;
        cancelled(stop)?;
        // A bounded reader prevents the verifier from consuming the next TAR member.
        provision::write_pinned_file(root, &entry.pin, (&mut reader).take(entry.pin.bytes), stop)?;
        pos = entry.offset.checked_add(entry.pin.bytes).ok_or(Failure::Integrity)?;
    }
    Ok(())
}

fn unpack_zip(mut archive: &File, root: &Path, entries: impl Iterator<Item=Entry>, stop: &AtomicBool) -> Result<(), Failure> {
    for entry in entries {
        cancelled(stop)?;
        archive.seek(SeekFrom::Start(entry.offset)).map_err(|_|Failure::Storage)?;
        let packed = (&mut archive).take(entry.packed);
        if entry.stored {
            provision::write_pinned_file(root, &entry.pin, packed, stop)?;
        } else {
            provision::write_pinned_file(root, &entry.pin, DeflateDecoder::new(packed), stop)?;
        }
    }
    Ok(())
}

fn unpack_data(root: &Path, data: PinnedText, stop: &AtomicBool,
    fetch: impl Fn(&AssetInfo, &mut File, &AtomicBool) -> Result<(),Failure>) -> Result<(),Failure> {
    let assets = parse_assets(data).ok_or(Failure::Integrity)?;
    let entries = parse_entries(data, &assets).ok_or(Failure::Integrity)?;
    for (index,asset) in assets.iter().enumerate() {
        cancelled(stop)?;
        // Anonymous/private tempfile only; no downloaded executable is run.
        let mut archive = tempfile::tempfile_in(root).map_err(|_|Failure::Storage)?;
        fetch(&asset.info,&mut archive,stop)?;
        let pins = entries.iter().filter(|entry| entry.asset==index).map(|e| Entry {
            asset:e.asset,pin:copy_pin(&e.pin),offset:e.offset,packed:e.packed,stored:e.stored,
        });
        match asset.codec {
            Codec::TarGzip => unpack_tar(&archive,root,pins,stop)?,
            Codec::Zip => unpack_zip(&archive,root,pins,stop)?,
        }
        drop(archive);
    }
    for supplement in data.supplements {
        cancelled(stop)?;
        provision::write_pinned_file(root,&supplement.pin,supplement.data,stop)?;
    }
    Ok(())
}

fn verify_data(root: &Path, data: PinnedText) -> Result<(),Failure> {
    let assets = parse_assets(data).ok_or(Failure::Integrity)?;
    let entries = parse_entries(data, &assets).ok_or(Failure::Integrity)?;
    let mut pins = entries.into_iter().map(|entry|entry.pin).collect::<Vec<_>>();
    pins.extend(data.supplements.iter().map(|item|copy_pin(&item.pin)));
    provision::verify_tree(root,&pins)
}

fn install_data(name: &str, data: PinnedText, stop:&AtomicBool) -> Result<(),Failure> {
    provision::install_private(name, stop, |root| verify_data(root,data),
        |root|unpack_data(root,data,stop,provision::download_verified))
}

pub(super) fn install(id:&str, stop:&AtomicBool) -> Result<(),Failure> {
    let runtime = runtime().ok_or(Failure::Unsupported)?;
    let group = GROUPS.iter().find(|g|g.id==id).ok_or(Failure::Unsupported)?;
    // Non-reentrant private installer lease: install runtime, then group.
    install_data(NODE_DIR,runtime,stop)?;
    install_data(group.dir,group.data,stop)
}

fn cli(kind:ServerKind) -> Option<(&'static str, &'static str)> {
    Some(match kind {
        ServerKind::Python=>("node_modules/pyright/langserver.index.js","--stdio"),
        ServerKind::TypeScript=>("node_modules/typescript-language-server/lib/cli.mjs","--stdio"),
        ServerKind::Html=>("node_modules/vscode-langservers-extracted/bin/vscode-html-language-server","--stdio"),
        ServerKind::Css=>("node_modules/vscode-langservers-extracted/bin/vscode-css-language-server","--stdio"),
        ServerKind::Json=>("node_modules/vscode-langservers-extracted/bin/vscode-json-language-server","--stdio"),
        ServerKind::Bash=>("node_modules/bash-language-server/out/cli.js","start"),
        _=>return None,
    })
}

fn private_file(root:&Path, relative:&str) -> Option<std::path::PathBuf> {
    let path = root.join(relative);
    for ancestor in path.parent()?.ancestors().take_while(|p|p.starts_with(root)) {
        if !managed::plain_dir(ancestor) || !crate::update::private_data_member(ancestor) {
            return None;
        }
    }
    managed::open_private(&path).ok()?;
    Some(path)
}

pub(super) fn present(kind: ServerKind) -> bool {
    let Some(group)=GROUPS.iter().find(|g|g.kinds.contains(&kind)) else {return false};
    let Ok(base)=managed::root(false) else {return false};
    // An existing but invalid/partial candidate remains present. Never follow
    // a reparse point or silently fall back to PATH after an explicit provision.
    !std::fs::symlink_metadata(base.join(group.dir))
        .is_err_and(|err|err.kind()==std::io::ErrorKind::NotFound)
}

pub(super) fn program(kind: ServerKind) -> Option<Program> {
    if !present(kind) {return None;}
    let group = GROUPS.iter().find(|g|g.kinds.contains(&kind))?;
    runtime()?;
    let runtime_root = provision::private_dir(NODE_DIR)?;
    let package_root = provision::private_dir(group.dir)?;
    let (script,arg) = cli(kind)?;
    let script = private_file(&package_root,script)?;
    let node = private_file(&runtime_root,if cfg!(windows) {"node.exe"} else {"node"})?;
    // Discovery is deliberately cheap. The full 12k-file tree and runtime
    // digests are checked on the existing worker before any process launch.
    Some(Program {
        program:node,
        args:vec![script.into_os_string().into_string().ok()?,arg.to_owned()],
        env:Vec::new(), // Managed environment sanitization is centralized in process.rs.
    })
}

pub(super) fn validate_launch(kind:ServerKind, candidate:&Program) -> bool {
    let Some(group) = GROUPS.iter().find(|g|g.kinds.contains(&kind)) else {return false};
    let Some(expected) = program(kind) else {return false};
    if expected.program != candidate.program || expected.args != candidate.args
        || candidate.env.len()>1 || candidate.env.iter().any(|(name,_)|name!="PATH") {
        return false;
    }
    let Some(runtime_root)=provision::private_dir(NODE_DIR) else {return false};
    let Some(package_root)=provision::private_dir(group.dir) else {return false};
    let Some(runtime_data)=runtime() else {return false};
    verify_data(&runtime_root,runtime_data).is_ok() && verify_data(&package_root,group.data).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_pins_and_cli_paths_match_catalog() {
        for data in RUNTIMES {
            let assets=parse_assets(data).unwrap();
            assert_eq!(assets.len(),1);
            let entries=parse_entries(data,&assets).unwrap();
            assert_eq!(entries.len(),2);
            assert!(entries.iter().any(|x|x.pin.relative=="LICENSE"));
            assert!(entries.iter().any(|x|x.pin.executable));
        }
        for group in GROUPS {
            let assets=parse_assets(group.data).unwrap();
            let entries=parse_entries(group.data,&assets).unwrap();
            assert!(entries.iter().all(|e|!e.pin.executable));
            for kind in group.kinds {
                let (script,_)=cli(*kind).unwrap();
                assert!(entries.iter().any(|e|e.pin.relative==script));
            }
        }
    }
    #[test]
    fn invalid_pins_and_cancellation_fail_closed() {
        let data=PinnedText{supplements:&[],assets:"example\thttps://registry.npmjs.org/foo/-/foo-1.0.0.tgz\t100\tbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\tTarGzip\n",files:"0\tx\t7\twrong\t0\t1\t0\t0\n"};
        let assets=parse_assets(data).unwrap();
        assert!(parse_entries(data,&assets).is_none());
        let stopped=AtomicBool::new(true);
        assert_eq!(discard(&mut io::repeat(0),1,&stopped),Err(Failure::Cancelled));
    }

    // Optional isolated test of the actual Rust byte-pinned installer. Test
    // fixtures must be exact previously verified public archive bytes; no network.
    #[test]
    #[ignore = "requires RUSTCODE_NODE_ARCHIVE_FIXTURE and isolated disk space"]
    fn offline_archive_fixture_verifies_all_providers() {
        let src=std::env::var_os("RUSTCODE_NODE_ARCHIVE_FIXTURE").expect("fixture");
        let src=std::path::PathBuf::from(src);
        let stop=AtomicBool::new(false);
        let temp=tempfile::tempdir().unwrap();
        let items=std::iter::once((NODE_DIR,runtime().unwrap()))
            .chain(GROUPS.into_iter().map(|g|(g.dir,g.data)));
        for (name,data) in items {
            let root=temp.path().join(name);
            std::fs::create_dir(&root).unwrap();
            #[cfg(unix)] {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&root,std::fs::Permissions::from_mode(0o700)).unwrap();
            }
            unpack_data(&root,data,&stop,|info,output,_| {
                // Fixtures are keyed by exact expected archive SHA-256.
                let f=File::open(src.join(info.sha256)).map_err(|_|Failure::Storage)?;
                managed::verified_copy(f,output,info.bytes,info.sha256,&stop,Failure::Integrity)
            }).unwrap();
            verify_data(&root,data).unwrap();
        }
    }
}
