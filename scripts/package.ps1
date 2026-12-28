<#
  Lays out the DubFitter\ folder from a finished release build and zips it.
  Run from anywhere after:
    cd ui; npm ci; npm run build; cd ..
    cargo build --release -p cli -p desktop
#>
param(
    [Parameter(Mandatory)][string]$Version,
    [string]$Bin = "target\release"
)
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")

$out = "DubFitter"
if (Test-Path $out) { throw "$out already exists; remove it first" }

function New-Folder([string]$path) {
    New-Item -ItemType Directory -Force -Path $path | Out-Null
    $path
}

New-Folder $out | Out-Null
Copy-Item "$Bin\dubfit.exe", "$Bin\dubfit-gui.exe" $out
Copy-Item LICENSE "$out\LICENSE.txt"
Copy-Item THIRD-PARTY-NOTICES.md, crates\tools\tools.lock.toml $out

# One folder per external tool (names from tools.lock.toml).
foreach ($m in (Select-String -Path crates\tools\tools.lock.toml -Pattern '^name = "(.+)"')) {
    New-Folder "$out\tools\$($m.Matches[0].Groups[1].Value)" | Out-Null
}
Set-Content "$out\tools\dee\PUT-DEE-HERE.txt" @"
Dolby Encoding Engine (DEE 6.7) cannot be downloaded (Dolby licence).
Copy your DEE folder here (dee_ddp_encoder.exe, dee_dthd_encoder.exe, ...),
or point Settings -> Tools -> dee at your installation.
"@
Set-Content "$out\tools\mpv\README.txt" @"
Put libmpv-2.dll here, or use Settings -> Tools -> Download.
Without it the editor shows still frames instead of video.
"@

# Fonts bundled into dubfit-gui.exe (SIL OFL 1.1).
Copy-Item ui\public\licenses\* (New-Folder "$out\licenses\fonts")

# The UnRAR source is compiled into both exes; its licence must ship with them.
$metadata = cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc
if ($LASTEXITCODE) { throw "cargo metadata failed" }
$crates = ($metadata | ConvertFrom-Json).packages | Where-Object source
$unrar = $crates | Where-Object name -eq "unrar_sys" | Select-Object -First 1
if (-not $unrar) { throw "unrar_sys is not in the dependency tree" }
Copy-Item (Join-Path (Split-Path $unrar.manifest_path) "vendor\unrar\license.txt") (New-Folder "$out\licenses\unrar")

# The Rust crates and npm packages compiled into the exes, and the WebView2
# loader: every licence text once, under the packages it covers.
$packages = @($crates | ForEach-Object {
    [pscustomobject]@{ Name = "$($_.name) $($_.version)"; Licence = $_.license; Url = $_.repository; Dir = Split-Path $_.manifest_path }
})
$packages += "preact", "@tauri-apps/api" | ForEach-Object {
    $dir = (Resolve-Path "ui\node_modules\$_").Path
    $p = Get-Content -Raw "$dir\package.json" | ConvertFrom-Json
    [pscustomobject]@{ Name = "$($p.name) $($p.version)"; Licence = $p.license; Url = "https://www.npmjs.com/package/$_"; Dir = $dir }
}
$texts = [ordered]@{}
$list = foreach ($p in $packages) {
    $files = @(Get-ChildItem -Recurse -File $p.Dir | Where-Object Name -match '^(licen[cs]e|copying|copyright|notice|unlicense)([-_.].*)?$')
    foreach ($f in $files) {
        $text = [IO.File]::ReadAllText($f.FullName).Replace("`r`n", "`n").Trim()
        if (-not $texts.Contains($text)) { $texts[$text] = @() }
        if ($texts[$text] -notcontains $p.Name) { $texts[$text] += $p.Name }
    }
    "$($p.Name) | $($p.Licence) | $($p.Url)" + $(if (-not $files) { " | no licence text in the package" })
}
$texts[[IO.File]::ReadAllText((Resolve-Path crates\desktop\licenses\WebView2-SDK.txt).Path).Trim()] = @("Microsoft WebView2 SDK (WebView2LoaderStatic.lib)")
$rule = "=" * 78
$body = foreach ($t in $texts.GetEnumerator()) { "$rule`n$($t.Value -join ', ')`n$rule`n`n$($t.Key)`n" }
Set-Content -Encoding utf8 "$out\licenses\packages.txt" (@("Rust crates and npm packages in dubfit.exe and dubfit-gui.exe: name, licence, source.", "The licence texts follow the list.", "") + $list + "" + $body)

# libsoxr (LGPL-2.1-or-later) is linked statically: ship its licence and source.
$soxr = New-Folder "$out\licenses\libsoxr"
Copy-Item crates\resample\libsoxr\LICENCE "$soxr\LICENCE.txt"
Copy-Item crates\resample\libsoxr\COPYING.LGPL "$soxr\COPYING.LGPL.txt"
Copy-Item -Recurse crates\resample "$soxr\resample-crate"
Set-Content "$soxr\NOTICE.txt" @"
Dub Fitter uses libsoxr 0.1.3 (the SoX Resampler library),
Copyright (c) 2007-2018 robs@users.sourceforge.net,
licensed under the GNU Lesser General Public License v2.1 or later (LICENCE.txt,
COPYING.LGPL.txt). Modified for Dub Fitter: rint.h and soxr-config.h changed,
unused files removed.

It is compiled from the source in resample-crate\libsoxr and linked statically
into dubfit.exe and dubfit-gui.exe. To use a modified libsoxr, change that
source in the Dub Fitter repository and rebuild:
https://github.com/vanchaxy/dubfit
"@

Set-Content "$out\README.txt" @"
Dub Fitter $Version

  dubfit-gui.exe   the app (needs the WebView2 runtime, included in Windows 10/11)
  dubfit.exe       the command line and the headless MCP server
  tools\           external tools, one folder each: Settings -> Tools downloads
                   them after confirmation or takes your own path
  tools.lock.toml  pinned tool versions, URLs and checksums
  licenses\        licences of bundled third-party code and fonts

Source and documentation: https://github.com/vanchaxy/dubfit
Licence: GNU AGPL-3.0 (LICENSE.txt), with an exception for UnRAR
(THIRD-PARTY-NOTICES.md)
"@

$zip = "DubFitter-$Version-windows-x64.zip"
Compress-Archive -Path $out -DestinationPath $zip -Force
Write-Host "wrote $zip"
