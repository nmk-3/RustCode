#!/bin/bash
# Target-native ARM64/Intel build recipe only; no SDK/gem install/upload.
set -euo pipefail
umask 077
src=$(cd "$(dirname "$0")" && pwd -P)
test "$#" = 2
target=$1
lab=$2
case "$target" in
  macos-arm64) machine=arm64; triple=aarch64-apple-darwin; openssl_target=darwin64-arm64-cc;;
  macos-x86_64) machine=x86_64; triple=x86_64-apple-darwin; openssl_target=darwin64-x86_64-cc;;
  *) echo "Expected macos-arm64 or macos-x86_64" >&2; exit 1;;
esac
test "$(/usr/bin/uname -s)" = Darwin
test "$(/usr/bin/uname -m)" = "$machine"
test "$(/usr/sbin/sysctl -n sysctl.proc_translated 2>/dev/null || true)" != 1
if test "$machine" = x86_64; then
  test "$(/usr/sbin/sysctl -n hw.optional.arm64 2>/dev/null || true)" != 1
fi
case "$lab" in /*) ;; *) echo "An absolute fresh private build path is required" >&2; exit 1;;esac
case "$lab" in *[!a-zA-Z0-9_./-]*) echo "Build path must not contain spaces/metacharacters; test relocation will use spaces" >&2; exit 1;;esac
mkdir -m 700 "$lab"
lab=$(cd "$lab" && pwd -P)
(cd "$src" && /usr/bin/shasum -a 256 -c SHA256SUMS)
cp "$src"/sources/*.tar.* "$lab/"
cp "$src"/unpack.py "$lab/"
cd "$lab"
python3 unpack.py
mkdir -m 700 "$lab/home" "$lab/tmp" "$lab/deps"
export HOME="$lab/home" TMPDIR="$lab/tmp" PATH=/usr/bin:/bin
# Approved hosted profiles from GitHub's macOS runner image inventory.
# The independently validated local ARM profile remains usable for review only.
case "$target" in
  macos-arm64) approved=/Applications/Xcode_26.6.app/Contents/Developer; expected_version=26.6; expected_build=17F113;;
  macos-x86_64) approved=/Applications/Xcode_16.4.app/Contents/Developer; expected_version=16.4; expected_build=16F6;;
esac
developer=${RUSTCODE_XCODE_DEVELOPER_DIR:-$approved}
if [[ "$developer" = /Applications/Xcode-27.2.app/Contents/Developer && "$target" = macos-arm64 && "${GITHUB_ACTIONS:-}" != true ]]; then
  expected_version=27.2; expected_build=''; approved="$developer"
fi
test "$developer" = "$approved" && test -d "$developer"
test "$(cd "$developer" && pwd -P)" = "$developer"
xcode_info=$(DEVELOPER_DIR="$developer" /usr/bin/xcodebuild -version)
test "$(printf '%s\n' "$xcode_info" | head -n1)" = "Xcode $expected_version"
actual_build=$(printf '%s\n' "$xcode_info" | sed -n 's/^Build version //p')
test -n "$actual_build"
if [[ -n "$expected_build" ]]; then test "$actual_build" = "$expected_build"; fi
export SDKROOT="$developer/Platforms/MacOSX.platform/Developer/SDKs/MacOSX.sdk"
export CC="$developer/Toolchains/XcodeDefault.xctoolchain/usr/bin/clang"
export CXX="$developer/Toolchains/XcodeDefault.xctoolchain/usr/bin/clang++"
export AR="$developer/Toolchains/XcodeDefault.xctoolchain/usr/bin/ar"
export RANLIB="$developer/Toolchains/XcodeDefault.xctoolchain/usr/bin/ranlib"
# Bind the canonical compiler to the approved installed Xcode and Apple signature.
real_compiler=$(python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$CC")
case "$real_compiler" in "$developer"/Toolchains/XcodeDefault.xctoolchain/usr/bin/*) ;; *) exit 1;; esac
/usr/bin/codesign --verify --strict -R='anchor apple' "$real_compiler"
clang_line=$("$CC" --version | head -n1)
printf '%s\n' "$clang_line" | grep -E '^Apple clang version [0-9]+\.[0-9]+\.[0-9]+ \(clang-[0-9.]+\)$'
if [[ "$expected_version" = 27.2 ]]; then
  test "$clang_line" = 'Apple clang version 21.0.0 (clang-2100.4.1.1)'
fi
sdk_version=$(DEVELOPER_DIR="$developer" /usr/bin/xcodebuild -version -sdk macosx SDKVersion)
sdk_build=$(DEVELOPER_DIR="$developer" /usr/bin/xcodebuild -version -sdk macosx ProductBuildVersion)
[[ "$sdk_version" =~ ^[0-9.]+$ ]] && [[ "$sdk_build" =~ ^[0-9A-Za-z]+$ ]]
real_sdk=$(python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$SDKROOT")
case "$real_sdk" in "$developer"/Platforms/MacOSX.platform/Developer/SDKs/*) ;; *) exit 1;; esac
toolchain="Xcode $expected_version ($actual_build); $clang_line; macOS SDK $sdk_version ($sdk_build); native $machine deployment14.0"
export MACOSX_DEPLOYMENT_TARGET=14.0
export CFLAGS="-O2 -arch $machine -isysroot $SDKROOT -mmacosx-version-min=14.0"
export LDFLAGS="-arch $machine -isysroot $SDKROOT -mmacosx-version-min=14.0"
unset RUBYOPT RUBYLIB GEM_HOME GEM_PATH BUNDLE_GEMFILE DEVELOPER_DIR CPATH LIBRARY_PATH DYLD_LIBRARY_PATH
cd "$lab/yaml-0.2.7"
./configure --prefix="$lab/deps" --disable-shared --enable-static > "$lab/yaml-config.log" 2>&1
make -j2 > "$lab/yaml-build.log" 2>&1
make install > "$lab/yaml-install.log" 2>&1
cd "$lab/openssl-3.5.10"
/usr/bin/perl Configure "$openssl_target" no-shared no-tests no-module no-docs --prefix="$lab/deps" --openssldir=/etc/ssl --libdir=lib > "$lab/openssl-config.log" 2>&1
make -j2 build_libs > "$lab/openssl-build.log" 2>&1
make install_dev > "$lab/openssl-install.log" 2>&1
export PKG_CONFIG=/usr/bin/false
cd "$lab/ruby-3.4.13"
./configure --prefix=/rustcode-runtime --enable-load-relative --disable-install-doc --disable-shared --disable-yjit --without-gmp --with-openssl-dir="$lab/deps" --with-libyaml-dir="$lab/deps" > "$lab/ruby-config.log" 2>&1
make -j2 > "$lab/ruby-build.log" 2>&1
make -j2 install DESTDIR="$lab/stage" > "$lab/ruby-install.log" 2>&1
cd "$lab"
mv stage/rustcode-runtime 'moved runtime spaces'
mv deps deps-hidden
mv ruby-3.4.13 ruby-source-hidden
runtime="$lab/moved runtime spaces"
mkdir -m 700 "$runtime/licenses"
cp "$src"/licenses/* "$runtime/licenses/"
# Replace the local native proof notice with actual CI runner provenance.
printf '%s\n' "RustCode private Ruby 3.4.13 review candidate" "Native target: $target / $triple" "Runner macOS: $(/usr/bin/sw_vers -productVersion)" "Toolchain: $toolchain" "Deployment target: 14.0" "Ruby/OpenSSL/libyaml exact official sources and SHA256SUMS shipped separately." "Apple SDK files are not distributed." "Activation requires associated native same-tag CI proof." > "$runtime/licenses/BUILD-NOTICE.txt"
"$runtime/bin/ruby" -rrbconfig -ropenssl -rpsych -rrubygems -e 'abort unless RUBY_VERSION=="3.4.13" && OpenSSL::OPENSSL_LIBRARY_VERSION.include?("3.5.10") && Psych.libyaml_version==[0,2,7]; puts RbConfig::CONFIG["prefix"]; puts RbConfig::CONFIG["arch"]; %w[bundler logger prism rbs].each{|n|puts "#{n}=#{Gem::Specification.find_all_by_name(n).map(&:version).join(",")}"}'
arch=$("$runtime/bin/ruby" -rrbconfig -e 'puts RbConfig::CONFIG["arch"]')
case "$arch" in "$machine"-darwin*) ;; *) echo "Wrong native Ruby arch: $arch" >&2; exit 1;; esac
echo "Native $target build staged under $runtime; verify exact resulting archive and native receipt before permitting release download."
