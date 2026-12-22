# Build both PDFStudio.exe (PDF/EPUB/MOBI/DOCX Reader) and single-file PDFStudio_Setup.exe
$ErrorActionPreference = "Stop"

$root = $PSScriptRoot
if ($env:DLLTOOL_DIR -and (Test-Path $env:DLLTOOL_DIR)) {
    $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:DLLTOOL_DIR;$env:PATH"
} else {
    $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
}

Push-Location $root
try {
    Write-Host "[1/4] Building release PDFStudio.exe..." -ForegroundColor Cyan
    cargo build --release --bin PDFStudio

    Write-Host "[2/4] Staging portable folder & assets/payload.zip..." -ForegroundColor Cyan
    $giftDir = Join-Path $root "release_gift\PDFStudio_v3_0"
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $giftDir
    New-Item -ItemType Directory -Force -Path $giftDir | Out-Null

    Copy-Item "$root\target\release\PDFStudio.exe" "$giftDir\PDFStudio.exe"
    Copy-Item "$root\pdfium\pdfium.dll" "$giftDir\pdfium.dll"
    Copy-Item "$root\assets\app_icon.ico" "$giftDir\app_icon.ico"
    Copy-Item "$root\LICENSE" "$giftDir\LICENSE.txt"
    Copy-Item "$root\pdfium\LICENSE" "$giftDir\LICENSE_PDFIUM.txt"
    Copy-Item "$root\THIRD_PARTY_LICENSES.md" "$giftDir\THIRD_PARTY_LICENSES.md"
    Copy-Item "$root\HUONG_DAN_SU_DUNG.txt" "$giftDir\HUONG_DAN_SU_DUNG.txt"

    $payloadZip = Join-Path $root "assets\payload.zip"
    Remove-Item -Force -ErrorAction SilentlyContinue $payloadZip
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [System.IO.Compression.ZipFile]::CreateFromDirectory($giftDir, $payloadZip, [System.IO.Compression.CompressionLevel]::Optimal, $false)

    Write-Host "[3/4] Building single-file installer PDFStudio_Setup.exe..." -ForegroundColor Cyan
    cargo build --release --features installer --bin PDFStudio_Setup

    Write-Host "[4/4] Copying release_gift\PDFStudio_Setup.exe & portable ZIP..." -ForegroundColor Cyan
    Copy-Item "$root\target\release\PDFStudio_Setup.exe" "$root\release_gift\PDFStudio_Setup.exe" -Force
    $giftZip = Join-Path $root "release_gift\PDFStudio_v3_0_Portable.zip"
    Remove-Item -Force -ErrorAction SilentlyContinue $giftZip
    [System.IO.Compression.ZipFile]::CreateFromDirectory($giftDir, $giftZip, [System.IO.Compression.CompressionLevel]::Optimal, $true)

    Write-Host "DONE!" -ForegroundColor Green
} finally {
    Pop-Location
}
