# Makes the scratch install every `chase launch app` / `chase check` runs Apex against (chase.toml [data]): a copy of
# a Black Ops III install's deffiles, its GDT folder list and a few GDTs, plus empty folders for the settings, session,
# backups and ToolsGfx cache. Nothing is written to the install it copies from.
#
#   $env:APEX_TEST_BO3   the Black Ops III folder to copy from (required)
#   $env:APEX_TEST_GDTS  optional: GDT file names in source_data to copy, separated by ';' (default: the 8 smallest
#                        over 2 KB)
#   $env:APEX_TEST_CASES     "off" leaves out the case GDTs (default: on). Each case is one GDT with the files its asset
#                            names, and the kick-table sidecar. assets.md lists them.
#   -Bulk                    also copies the 50 GDTs in $bulkGdts (about 19,500 assets, 14.6 MB) for perf runs. Their
#                            files aren't copied, so their file rows show as missing.
param([Parameter(Mandatory = $true)][string]$Data, [switch]$Bulk)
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
# Image caches are named after their source file (as APE converted it, often .tiff): <name>.<ext>_<n>_<hash>.lz4, under
# a folder per class. $images holds the lower-case base names of the images whose caches to copy.
function Copy-ImageCaches([hashtable]$images) {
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
    Copy-ImageCaches $images
}

# The cases (assets.md says which asset each one opens). Each is one GDT, copied with the files its asset names: directly,
# or through the assets it names (a material's image rows, a model's skinOverride materials and their images), and the
# image caches of those images. Kick: the GDT gets a .gdtx sidecar with the weapon-tech block (24 wtKick rows).
if ($env:APEX_TEST_CASES -eq 'off') { $cases = @() } else { $cases = @(
    @{ Gdt = 'ak47_stats.gdt'; Asset = 'h1_ak47_mp'; Kick = $true }      # kick table: 24 wtKick rows
    @{ Gdt = 'entitysoundimpacts.gdt'; Asset = 'entity_rifle_player' }   # key matrix: 8 rows by 4 columns
    @{ Gdt = 'entityfximpacts.gdt'; Asset = 'entity_enter' }             # key matrix: 10 rows by 6 columns
    @{ Gdt = 'ww2_foliage_model_files.gdt'; Asset = 'mtl_fan_palm_tree_bark_01' }   # material with image file rows
    @{ Gdt = 'ww2_foliage_model_files.gdt'; Asset = 'i_fan_palm_tree_bark_01_c' }   # image: a file row (baseImage)
    @{ Gdt = 'melee_bowie.gdt'; Asset = 't7_loot_melee_bowie_view_ub' }             # model: skinOverride, 4 surfaces
) }
$caseImages = @{}
$fileRx = '\.(xmodel_bin|xmodel_export|xanim_bin|xanim_export|tif|tiff|png|tga|exr)$'

function Get-GdtText([string]$path) {
    [IO.File]::ReadAllText($path, [Text.Encoding]::GetEncoding(1252))
}

function Test-AssetName([string]$text, [string]$name) {
    [regex]::IsMatch($text, '(?m)^\s*"' + [regex]::Escape($name) + '"\s*[\(\[]')
}

# Copies the files asset $asset of $text names, following the asset names it holds (depth-limited).
function Copy-CaseFiles([string]$text, [string]$asset, [int]$depth) {
    if ($depth -gt 4) { return }
    $block = [regex]::Match($text, '(?ms)^\s*"' + [regex]::Escape($asset) + '"\s*[\(\[][^\r\n]*\r?\n\s*\{(.*?)^\s*\}')
    if (-not $block.Success) { return }
    foreach ($pair in [regex]::Matches($block.Groups[1].Value, '"([^"\r\n]*)"\s+"([^"\r\n]*)"')) {
        foreach ($token in [regex]::Split($pair.Groups[2].Value, '\\r\\n|\s+')) {
            if (-not $token) { continue }
            $path = $token.Replace('\\', '\').Replace('/', '\').TrimStart('\')
            if ($path -match $fileRx) {
                foreach ($root in '', 'model_export', 'xanim_export', 'texture_assets') {
                    $rel = if ($root) { Join-Path $root $path } else { $path }
                    if (Copy-Rel $rel) {
                        # An xmodel_bin is the compiled form of its export (xmodel_export): the preview reads both.
                        if ($rel -match '\.xmodel_bin$') { Copy-Rel ([IO.Path]::ChangeExtension($rel, '.xmodel_export')) | Out-Null }
                        if ($rel -match '\.(tif|tiff|png|tga|exr)$') { $caseImages[[IO.Path]::GetFileNameWithoutExtension($rel).ToLowerInvariant()] = $true }
                        break
                    }
                }
            } elseif (Test-AssetName $text $token) {
                Copy-CaseFiles $text $token ($depth + 1)
            }
        }
    }
}

foreach ($case in $cases) {
    $gdtFile = Join-Path $source $case.Gdt
    if (-not (Test-Path -LiteralPath $gdtFile)) { continue }
    Copy-Item -Force -LiteralPath $gdtFile (Join-Path $install 'source_data')
    $sidecar = "${gdtFile}x"
    if (Test-Path -LiteralPath $sidecar) { Copy-Item -Force -LiteralPath $sidecar (Join-Path $install 'source_data') }
    Copy-CaseFiles (Get-GdtText $gdtFile) $case.Asset 0
    if ($case.Kick) {
        # weapon-tech's record list (wtKick1..wtKick24, the fixture manifest's max): ads,gun,bullet,dir,dev,sMin,sMax,pitchScale.
        $rows = foreach ($i in 1..24) {
            $n = $i - 1
            $ads = $n % 2
            $gun = [math]::Floor($n / 2) % 2
            $bullet = $n % 6
            $dir = ($n * 15) % 360
            "`t`t`"wtKick$i`" `"$ads,$gun,$bullet,$dir,1.5,0.35,1.3,1`"`r`n"
        }
        $block = "`t`"$($case.Asset)`" ( `"weapon-tech`" )`r`n`t{`r`n`t`t`"wtEnabled`" `"1`"`r`n" + ($rows -join '') + "`t}`r`n"
        [IO.File]::WriteAllText((Join-Path $install "source_data\$($case.Gdt)x"), "{`r`n$block}`r`n")
    }
}
Copy-ImageCaches $caseImages

# -Bulk: 50 GDTs chosen for perf runs (the smallest bytes per asset, at least 50 files and 3,000 assets). Their files
# aren't copied.
if ($Bulk) {
    $bulkGdts = @(
        'impactsfxtables.gdt', 'impactsoundstables.gdt', 'physicsettings.gdt', 'wpn_t7_camo.gdt', 's2_prussia_models.gdt',
        'weaponattachments.gdt', 'special_flammenwerfer_s2.gdt', 'mwr_lsr2_model_files.gdt', 'ww2_lsr_model_files.gdt',
        'ww2_foliage_2_model_files.gdt', 'mwr_brn_model_files.gdt', 'ww2_concrete_model_files.gdt', 'ww2_brick_model_files.gdt',
        'ww2_window_model_files.gdt', 'mwr_concrete_model_files.gdt', 'mwr_rubble_model_files.gdt', 's2_stalingrad_models.gdt',
        'mwr_ctk_model_files.gdt', 'rumble.gdt', 'mwr_mp2_model_files.gdt', 'mwr_bla_model_files.gdt', 'ww2_foliage_model_files.gdt',
        't7_rumble_assets.gdt', 'veh_t7_dlc3_raps_hydra.gdt', 'tracersettings.gdt', 'ww2_cor_material_output.gdt',
        'ww2_gib_model_files.gdt', 'wpn_t7_special_discgun_anims.gdt', 's2_stl_all_models.gdt', 's2_windows_bulk.gdt',
        's2_par_fences.gdt', 'bean_variants_s2.gdt', 'lasersettings.gdt', 'mwr_backlot_models.gdt', 's2_zombie_models.gdt',
        's2_berlin_models.gdt', 'ssi.gdt', 's2_wpn_xcam.gdt', 's2_london_all_models.gdt', 'playerfxtables.gdt',
        't7_images_zm_stalingrad_auto.gdt', 'ww2_cor2_material_output.gdt', 't7_generic_filter_sta_sentinel.gdt',
        'c_t8_wz_characters.gdt', 'hero_flamethrower.gdt', 'character_customization.gdt', 'mwr_backlot_model_files.gdt',
        'h1_karelia_models.gdt', 'shellshock_assets.gdt'
    )
    foreach ($name in $bulkGdts) {
        $gdtFile = Join-Path $source $name
        if (-not (Test-Path -LiteralPath $gdtFile)) { continue }
        Copy-Item -Force -LiteralPath $gdtFile (Join-Path $install 'source_data')
        $sidecar = "${gdtFile}x"
        if (Test-Path -LiteralPath $sidecar) { Copy-Item -Force -LiteralPath $sidecar (Join-Path $install 'source_data') }
    }
}

# The Stock Library (ap-stock): stocklib.exe and the stock.db it reads. Apex finds the helper through STOCKLIB_PATH and
# the database through BO3MODTOOLS_STOCK_DIR (both in chase.toml [env], pointing at {data}). The helper is the install's
# own bin\stocklib\stocklib.exe; the database is a copy of the one the real install's index made, read from
# %LOCALAPPDATA%\BO3ModTools\stock, placed under the hash of the fixture's install path (ap-stock's install_path.rs).
# Nothing is written to either. $env:APEX_TEST_STOCK=off leaves it out.
Add-Type -TypeDefinition @'
public static class StockHash {
    public static string Of(string canonical) {
        string text = canonical.ToLowerInvariant().Replace('/', '\\').TrimEnd('\\');
        ulong h = 14695981039346656037UL;
        foreach (byte b in System.Text.Encoding.UTF8.GetBytes(text)) { h ^= b; h = unchecked(h * 1099511628211UL); }
        return h.ToString("x16");
    }
}
'@
if ($env:APEX_TEST_STOCK -ne 'off') {
    $helper = Join-Path $bo3 'bin\stocklib\stocklib.exe'
    $realDb = Join-Path $env:LOCALAPPDATA ('BO3ModTools\stock\' + [StockHash]::Of((Resolve-Path -LiteralPath $bo3).ProviderPath) + '\stock.db')
    if ((Test-Path -LiteralPath $helper) -and (Test-Path -LiteralPath $realDb)) {
        New-Item -ItemType Directory -Force -Path (Join-Path $full 'stocklib') | Out-Null
        Copy-Item -Force -LiteralPath $helper (Join-Path $full 'stocklib\stocklib.exe')
        # chase builds this folder as its template and copies it to <target>\chase-data for each run, and Apex runs there:
        # the database goes under the hash of that run's install folder (<target>\chase-data\install).
        $runInstall = Join-Path (Join-Path (Split-Path -Parent $full) 'chase-data') 'install'
        $fixtureDb = Join-Path $full ('stock\' + [StockHash]::Of($runInstall) + '\stock.db')
        New-Item -ItemType Directory -Force -Path (Split-Path $fixtureDb) | Out-Null
        Copy-Item -Force -LiteralPath $realDb $fixtureDb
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
