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

# A real weapon to preview (AP-PREV): $env:APEX_TEST_PREVIEW_GDT names a GDT in source_data (default ar_an94.gdt when the
# install has it; "none" for no preview). It is copied with every file it names (anim and model exports, image sources)
# and what the renderer reads besides: the ToolsGfx shader cache, the techsetdefs and shader sources, the asset viewer's
# lighting (assetviewer.led, ssi.gdt) and the GDTs of its four skybox models, the image converter, the default and code
# images and the image caches made from every image named. Model caches aren't copied: Apex converts the exports into its
# own cache (APEX_TOOLSGFX_CACHE_DIR), and converts any image APE hasn't (the AN-94's PNGs have no APE cache).
function Copy-Rel([string]$rel) {
    $from = Join-Path $bo3 $rel
    if (-not (Test-Path -LiteralPath $from)) { return $false }
    $to = Join-Path $install $rel
    New-Item -ItemType Directory -Force -Path (Split-Path $to) | Out-Null
    Copy-Item -Recurse -Force -LiteralPath $from $to
    return $true
}
# Copies a GDT (path relative to the install) and the files it names. Image sources are copied unless $noExr and they're
# .exr (the skies' are hundreds of MB; their APE caches are enough). Every image named goes in $images, a cube's six faces
# included, so its caches are copied below.
function Copy-GdtWithFiles([string]$gdtRel, [hashtable]$images, [switch]$noExr) {
    if (-not (Copy-Rel $gdtRel)) { return }
    if (Test-Path -LiteralPath (Join-Path $bo3 "${gdtRel}x")) { Copy-Rel "${gdtRel}x" | Out-Null }
    $text = Get-Content -Raw -LiteralPath (Join-Path $bo3 $gdtRel)
    $named = [regex]::Matches($text, '"([^"]+\.(xmodel_bin|xmodel_export|xanim_bin|xanim_export|tif|tiff|png|tga|exr))"', 'IgnoreCase') |
        ForEach-Object { $_.Groups[1].Value.Replace('\', '\').Replace('/', '\').TrimStart('\') } | Sort-Object -Unique
    foreach ($f in $named) {
        $isImage = $f -match '\.(tif|tiff|png|tga|exr)$'
        if ($isImage) {
            $stem = [IO.Path]::GetFileNameWithoutExtension($f).ToLowerInvariant()
            $images[$stem] = $true
            $cube = [regex]::Match($stem, '^(.+)_(ft|bk|lf|rt|up|dn)$')
            if ($cube.Success) { foreach ($s in 'ft', 'bk', 'lf', 'rt', 'up', 'dn') { $images["$($cube.Groups[1].Value)_$s"] = $true } }
            if ($noExr -and $f -match '\.exr$') { continue }
        }
        foreach ($root in '', 'model_export', 'xanim_export', 'texture_assets') {
            $rel = if ($root) { Join-Path $root $f } else { $f }
            if (Test-Path -LiteralPath (Join-Path $bo3 $rel) -PathType Leaf) {
                Copy-Rel $rel | Out-Null
                break
            }
        }
    }
}
$previewGdt = if ($env:APEX_TEST_PREVIEW_GDT) { $env:APEX_TEST_PREVIEW_GDT } else { 'ar_an94.gdt' }
$previewPath = Join-Path $source $previewGdt
if ($previewGdt -ne 'none' -and (Test-Path -LiteralPath $previewPath)) {
    # ispc_texcomp64r.dll converts images APE hasn't. In an install with MTPlugins it's a proxy whose exports forward to
    # ispc_texcomp64r_orig.dll: without that beside it, the DLL loads with no exports, no image is converted and every
    # material draws black.
    foreach ($rel in 'share\raw\techsetdefs_stable_toolsgfx', 'share\raw\shaders_stable_toolsgfx',
        'share\assetconvert\ToolsGfx\shaders_modtools\v14\f8', 'share\raw\maps\mp\assetviewer.led', 'source_data\ssi.gdt',
        'bin\ispc_texcomp64r.dll', 'bin\ispc_texcomp64r_orig.dll', 'bin\openexr64r.dll', 'bin\openexr64r_orig.dll',
        'texture_assets\t7_default', 'texture_assets\code\env_brdf_generic.tif', 'texture_assets\code\env_brdf_glass.tif',
        'texture_assets\code\cone_lut.tif') {
        Copy-Rel $rel | Out-Null
    }
    # The renderer's built-in images by name (their sources may be missing; their caches are what it reads).
    $images = @{ 'env_brdf_generic' = $true; 'env_brdf_glass' = $true; 'cone_lut' = $true }
    foreach ($d in Get-ChildItem -File -Recurse -Path (Join-Path $install 'texture_assets')) { $images[$d.BaseName.ToLowerInvariant()] = $true }
    Copy-GdtWithFiles "source_data\$previewGdt" $images
    # The asset viewer's skies: the skybox models of the default_* SSIs (its four lighting states), found in the GDTs at
    # the top of model_export (t7_skybox.gdt, t7_techart_props.gdt in a stock install).
    $ssi = Get-Content -Raw -LiteralPath (Join-Path $source 'ssi.gdt')
    $skies = [regex]::Matches($ssi, '"default_(morning|day|sunset|night)"\s*\(\s*"ssi\.gdf"\s*\)\s*\{([^}]*)\}', 'IgnoreCase') |
        ForEach-Object { [regex]::Match($_.Groups[2].Value, '"skyboxmodel"\s+"([^"]+)"').Groups[1].Value } | Where-Object { $_ } | Sort-Object -Unique
    if ($skies) {
        $pattern = ($skies | ForEach-Object { '"' + [regex]::Escape($_) + '" \( "xmodel\.gdf" \)' }) -join '|'
        foreach ($g in Get-ChildItem -File -Path (Join-Path $bo3 'model_export') -Filter '*.gdt') {
            if (Select-String -LiteralPath $g.FullName -Pattern $pattern -Quiet) { Copy-GdtWithFiles "model_export\$($g.Name)" $images -noExr }
        }
    }
    # Image caches are named after their source file (as APE converted it, often .tiff): <name>.<ext>_<n>_<hash>.lz4,
    # under a folder per class.
    $cacheRoot = Join-Path $bo3 'share\assetconvert\ToolsGfx\images\v20'
    if ($images.Count -gt 0 -and (Test-Path $cacheRoot)) {
        foreach ($c in [IO.Directory]::EnumerateFiles($cacheRoot, '*.lz4', [IO.SearchOption]::AllDirectories)) {
            $name = [IO.Path]::GetFileName($c)
            $m = [regex]::Match($name, '^(.+?)\.(tif|tiff|png|tga|exr)_', 'IgnoreCase')
            if ($m.Success -and $images.ContainsKey($m.Groups[1].Value.ToLowerInvariant())) {
                Copy-Rel $c.Substring($bo3.TrimEnd('\').Length + 1) | Out-Null
            }
        }
    }
}

# A preview module for the recoil preview (AP-PREV-62 to -70): Apex.Shots' fixture simulator, on for every weapon.
$sim = Join-Path $PSScriptRoot '..\..\..\Apex.Shots\Fixtures\simulator\built\sim-fixture.dll'
if (Test-Path $sim) {
    $simDir = Join-Path $full 'extensions\sim-fixture'
    New-Item -ItemType Directory -Force -Path $simDir | Out-Null
    Copy-Item -Force $sim $simDir
    [IO.File]::WriteAllText((Join-Path $simDir 'extension.json'), @'
{ "apexSchema": 1, "id": "sim-fixture", "version": "1.0", "targets": ["weapon"], "enabledBy": "fxEnabled",
  "simulator": { "module": "sim-fixture.dll" },
  "sections": [ { "title": "Fixture",
    "fields": [ { "key": "fxEnabled", "kind": "toggle", "default": 1 }, { "key": "fxGain", "kind": "number", "default": 1 },
                { "key": "fxMode", "kind": "text" }, { "key": "fxNote", "kind": "text" } ] } ] }
'@)
}

# Apex.Shots' test extensions (weapon-tech: extension fields and the wtKick# record table).
$extensions = Join-Path $PSScriptRoot '..\..\..\Apex.Shots\Fixtures\extensions'
if (Test-Path $extensions) {
    New-Item -ItemType Directory -Force -Path (Join-Path $full 'extensions') | Out-Null
    Copy-Item -Recurse -Force (Join-Path $extensions '*') (Join-Path $full 'extensions')
}
