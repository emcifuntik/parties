#!/usr/bin/env pwsh
<#
.SYNOPSIS
  Builds the library of the Android client and puts it where Gradle packs it, or lints it with -Lint.
.DESCRIPTION
  ANDROID_NDK_HOME names the NDK (r30). The build is an optimised one: in a debug build wgpu names its objects, and
  the Vulkan driver of the emulator ends the process on such a name (docs/spikes/003-lurq-on-android.md, finding 11).
  With x86_64 the assembly of the AV1 decoder needs nasm on the PATH.

  After it, in host/: gradle :app:assembleDebug
.PARAMETER Target
  A phone, or the emulator on a computer with an Intel or AMD processor.
.PARAMETER Lint
  Run clippy on the crate and on parties-encdec, whose decoder and its test are compiled for Android alone, both with
  their tests, and build nothing for Gradle.
.EXAMPLE
  pwsh apps/parties-android/build.ps1 -Target x86_64-linux-android
#>
param(
  [ValidateSet('aarch64-linux-android', 'x86_64-linux-android')][string]$Target = 'aarch64-linux-android',
  [switch]$Lint
)
$ErrorActionPreference = 'Stop'

# minSdk in host/app/build.gradle.
$ApiLevel = 29
$Abi = @{ 'aarch64-linux-android' = 'arm64-v8a'; 'x86_64-linux-android' = 'x86_64' }[$Target]

if (-not $env:ANDROID_NDK_HOME) { throw 'ANDROID_NDK_HOME does not name an NDK' }
# One folder, named after the computer the NDK runs on.
$tools = (Get-Item "$env:ANDROID_NDK_HOME/toolchains/llvm/prebuilt/*").FullName.Replace('\', '/')
$program = if ($IsWindows) { '.exe' } else { '' }
$script = if ($IsWindows) { '.cmd' } else { '' }

# What the crates that compile C and C++ look for, and the linker for cargo.
$name = $Target.Replace('-', '_')
$compiler = "$tools/bin/$Target$ApiLevel-clang"
Set-Item "env:CC_$name" "$compiler$script"
Set-Item "env:CXX_$name" "$compiler++$script"
Set-Item "env:AR_$name" "$tools/bin/llvm-ar$program"
Set-Item "env:RANLIB_$name" "$tools/bin/llvm-ranlib$program"
Set-Item "env:CARGO_TARGET_$($name.ToUpperInvariant())_LINKER" "$compiler$script"
$env:ANDROID_PLATFORM = "android-$ApiLevel"
# CMake takes Visual Studio on Windows, which does not build for Android.
if ($IsWindows -and -not $env:CMAKE_GENERATOR) { $env:CMAKE_GENERATOR = 'Ninja' }

$manifest = "$PSScriptRoot/Cargo.toml"
if ($Lint) {
  cargo clippy --locked --all-targets --target $Target --manifest-path $manifest -- -D warnings
  if ($LASTEXITCODE) { exit $LASTEXITCODE }
  cargo clippy --locked --all-targets --target $Target --manifest-path "$PSScriptRoot/../../Cargo.toml" -p parties-encdec -- -D warnings
  exit $LASTEXITCODE
}

cargo build --locked --release --lib --target $Target --manifest-path $manifest
if ($LASTEXITCODE) { exit $LASTEXITCODE }
$built = (cargo metadata --locked --no-deps --format-version 1 --manifest-path $manifest | ConvertFrom-Json).target_directory

$packed = "$PSScriptRoot/host/app/src/main/jniLibs/$Abi"
New-Item -ItemType Directory -Force $packed | Out-Null
& "$tools/bin/llvm-strip$program" -o "$packed/libparties_android.so" "$built/$Target/release/libparties_android.so"
if ($LASTEXITCODE) { exit $LASTEXITCODE }
Copy-Item "$tools/sysroot/usr/lib/$Target/libc++_shared.so" $packed
Get-ChildItem $packed | ForEach-Object { '{0}/{1}: {2:n1} MB' -f $Abi, $_.Name, ($_.Length / 1MB) }
