# Makes the scratch install every `chase launch app` / `chase check` runs Apex against (chase.toml [data]): a copy of
# a Black Ops III install's deffiles, its GDT folder list and a few GDTs, plus empty folders for the settings, session,
# backups and ToolsGfx cache. Nothing is written to the install it copies from.
#
#   $env:APEX_TEST_BO3   the Black Ops III folder to copy from (required)
#   $env:APEX_TEST_GDTS  optional: GDT file names in source_data to copy, separated by ';' (default: the 8 smallest
#                        over 2 KB)
param([Parameter(Mandatory = $true)][string]$Data)
$ErrorActionPreference = 'Stop'

$bo3 = $env:APEX_TEST_BO3
if (-not $bo3) { throw 'Set APEX_TEST_BO3 to the Black Ops III folder the fixture copies deffiles and GDTs from.' }
if (-not (Test-Path (Join-Path $bo3 'deffiles')) -or -not (Test-Path (Join-Path $bo3 'source_data'))) {
    throw "APEX_TEST_BO3 ($bo3) has no deffiles or source_data folder."
}
$full = [IO.Path]::GetFullPath($Data)
if ($full.StartsWith([IO.Path]::GetFullPath($bo3), [StringComparison]::OrdinalIgnoreCase)) {
    throw "The fixture folder $full is inside the install it copies from."
}

$install = Join-Path $full 'install'
New-Item -ItemType Directory -Force -Path (Join-Path $install 'bin'), (Join-Path $install 'source_data') | Out-Null
foreach ($dir in 'data', 'settings', 'session', 'backups', 'toolsgfx') {
    New-Item -ItemType Directory -Force -Path (Join-Path $full $dir) | Out-Null
}
Copy-Item -Recurse -Force (Join-Path $bo3 'deffiles') $install
$list = Join-Path $bo3 'bin\converter_gdt_dirs_0.txt'
if (Test-Path $list) { Copy-Item -Force $list (Join-Path $install 'bin') }

$source = Join-Path $bo3 'source_data'
if ($env:APEX_TEST_GDTS) {
    $gdts = $env:APEX_TEST_GDTS.Split(';') | Where-Object { $_ } | ForEach-Object { Get-Item (Join-Path $source $_) }
} else {
    $gdts = Get-ChildItem -File -Path $source -Filter '*.gdt' | Where-Object { $_.Length -gt 2048 } |
        Sort-Object Length, Name | Select-Object -First 8
}
foreach ($gdt in $gdts) {
    Copy-Item -Force $gdt.FullName (Join-Path $install 'source_data')
    $sidecar = "$($gdt.FullName)x"
    if (Test-Path $sidecar) { Copy-Item -Force $sidecar (Join-Path $install 'source_data') }
}

# Apex.Shots' test extensions (weapon-tech: extension fields and the wtKick# record table).
$extensions = Join-Path $PSScriptRoot '..\..\..\Apex.Shots\Fixtures\extensions'
if (Test-Path $extensions) {
    New-Item -ItemType Directory -Force -Path (Join-Path $full 'extensions') | Out-Null
    Copy-Item -Recurse -Force (Join-Path $extensions '*') (Join-Path $full 'extensions')
}
