# Prepares this folder to build the Rust version of DDMRecorder with the GNU Rust toolchain
# (stable-x86_64-pc-windows-gnu) on a PC without MinGW and without Visual Studio.
# Run once per PC (and again after moving the folder), from this folder:
#   powershell -ExecutionPolicy Bypass -File .\setup_tools.ps1
#
# What it does:
#  1. installs the rustup component llvm-tools (download of about 100 MB);
#  2. copies its llvm-ar.exe to .tools\llvm-dlltool.exe (LLVM's ar works as dlltool when the
#     file has that name), with the two DLLs it needs;
#  3. writes the full path of that file into .cargo\config.toml (cargo needs a full path there).

$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path

rustup component add llvm-tools
if ($LASTEXITCODE -ne 0) { throw 'rustup component add llvm-tools failed' }

$sysroot = (rustc --print sysroot).Trim()
$host_triple = ((rustc -vV) | Where-Object { $_ -like 'host:*' }).Split(' ')[1]
$bin = Join-Path $sysroot "lib\rustlib\$host_triple\bin"
if (-not (Test-Path (Join-Path $bin 'llvm-ar.exe'))) { throw "llvm-ar.exe not found in $bin" }

$tools = Join-Path $here '.tools'
New-Item -ItemType Directory -Force $tools | Out-Null
Copy-Item (Join-Path $bin 'llvm-ar.exe') (Join-Path $tools 'llvm-dlltool.exe') -Force
Get-ChildItem $bin -Filter *.dll | ForEach-Object { Copy-Item $_.FullName $tools -Force }

$cfg = Join-Path $here '.cargo\config.toml'
$dll = (Join-Path $tools 'llvm-dlltool.exe').Replace('\', '/')
$text = [IO.File]::ReadAllText($cfg)
$text = [Text.RegularExpressions.Regex]::Replace($text, '"dlltool=[^"]*"', '"dlltool=' + $dll + '"')
[IO.File]::WriteAllText($cfg, $text, (New-Object Text.UTF8Encoding($false)))

Write-Host "OK. dlltool: $dll"
Write-Host 'Now: cargo build --release   (the program is target\release\ddmrecorder.exe)'
