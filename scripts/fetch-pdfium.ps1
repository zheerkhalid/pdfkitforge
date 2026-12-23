# Downloads the PDFium build that PDFKitForge is made for (BSD-3-Clause /
# Apache-2.0, prebuilt by github.com/bblanchon/pdfium-binaries) into
# third_party\pdfium. The build script packs it into PDFKitForge.exe.
# Usage: powershell -ExecutionPolicy Bypass -File scripts\fetch-pdfium.ps1
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$tag = "chromium/8125"
# SHA-256 of pdfium-win-x64.tgz for that tag (GitHub's published digest). A
# download that differs is refused, so the DLL packed into PDFKitForge.exe is
# always this exact build.
$sha256 = "9a964261760cff52570aabf038ab346d3a5034dd8b30d0d5fe8861235d356b8b"
$url = "https://github.com/bblanchon/pdfium-binaries/releases/download/$tag/pdfium-win-x64.tgz"
$dest = Join-Path $root "third_party\pdfium"
$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("pdfium-" + [guid]::NewGuid())
New-Item -ItemType Directory -Force $tmp | Out-Null
try {
    $tgz = Join-Path $tmp "pdfium.tgz"
    Write-Host "Downloading $url"
    Invoke-WebRequest -Uri $url -OutFile $tgz -UseBasicParsing
    $got = (Get-FileHash -Algorithm SHA256 $tgz).Hash.ToLowerInvariant()
    if ($got -ne $sha256) { throw "PDFium download has SHA-256 ${got}, expected ${sha256}: refusing it" }
    # Windows' own tar: the one of Git for Windows, often first on the PATH, takes "C:" for a host name.
    & (Join-Path $env:SystemRoot "System32\tar.exe") -xzf $tgz -C $tmp
    if ($LASTEXITCODE -ne 0) { throw "tar failed" }
    New-Item -ItemType Directory -Force $dest | Out-Null
    Copy-Item (Join-Path $tmp "bin\pdfium.dll") $dest -Force
    Copy-Item (Join-Path $tmp "LICENSE") (Join-Path $dest "LICENSE") -Force
    Copy-Item (Join-Path $tmp "VERSION") (Join-Path $dest "VERSION") -Force
    Copy-Item (Join-Path $tmp "licenses") $dest -Recurse -Force
    Write-Host "PDFium $tag ready in $dest"
} finally {
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
