# uni-edit one-line bootstrap installer for Windows x64.
#
#   powershell -ExecutionPolicy Bypass -c "irm https://raw.githubusercontent.com/drew2015hs/uni-edit/main/packaging/bootstrap.ps1 | iex"
#
# It downloads the matching release archive plus its SHA-256 sidecar,
# verifies the checksum, and runs the archive's own install.ps1. Only this
# bootstrap talks to the network; the inner installer stays offline.

[CmdletBinding()]
param(
    [Parameter()]
    [string]$Version = $env:UNI_EDIT_VERSION,

    [Parameter()]
    [string]$Prefix = $(if ($env:UNI_EDIT_PREFIX) { $env:UNI_EDIT_PREFIX } else { Join-Path $env:LOCALAPPDATA "Programs\uni-edit" }),

    [Parameter()]
    [switch]$Yes,

    [Parameter()]
    [switch]$NoModifyPath
)

$ErrorActionPreference = "Stop"
$Repo = if ($env:UNI_EDIT_REPO) { $env:UNI_EDIT_REPO } else { "drew2015hs/uni-edit" }
$Target = "x86_64-pc-windows-msvc"

function Fail([string]$Message) {
    throw "uni-edit bootstrap: $Message"
}

if (-not [Environment]::Is64BitOperatingSystem) {
    Fail "only 64-bit Windows is supported"
}
if ($env:PROCESSOR_ARCHITECTURE -eq "ARM64") {
    Fail "no prebuilt archive for Windows ARM64; see the README source build section"
}

$Mirror = $env:UNI_EDIT_BASE_URL
if (-not $Version) {
    if ($Mirror) {
        Fail "UNI_EDIT_BASE_URL requires -Version or UNI_EDIT_VERSION"
    }
    $latest = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/latest" `
        -Headers @{ "Accept" = "application/vnd.github+json" }
    $Version = $latest.tag_name
    if (-not $Version) {
        Fail "no published release found for $Repo"
    }
}
if ($Version -notmatch '^v') {
    $Version = "v$Version"
}
$BareVersion = $Version.TrimStart("v")
$ArchiveName = "uni-edit-$BareVersion-$Target.zip"
$BaseUrl = if ($Mirror) { $Mirror.TrimEnd("/") } else { "https://github.com/$Repo/releases/download/$Version" }

$WorkDir = Join-Path ([IO.Path]::GetTempPath()) ("uni-edit-bootstrap-" + [IO.Path]::GetRandomFileName())
New-Item -ItemType Directory -Path $WorkDir | Out-Null
try {
    Write-Host "Downloading $ArchiveName ($Version) ..."
    $ArchivePath = Join-Path $WorkDir $ArchiveName
    $SidecarPath = "$ArchivePath.sha256"
    Invoke-WebRequest -UseBasicParsing -Uri "$BaseUrl/$ArchiveName" -OutFile $ArchivePath
    Invoke-WebRequest -UseBasicParsing -Uri "$BaseUrl/$ArchiveName.sha256" -OutFile $SidecarPath

    $SidecarLine = (Get-Content -LiteralPath $SidecarPath -TotalCount 1)
    $Expected = ($SidecarLine -split '\s+')[0].ToLowerInvariant()
    $Sha256 = [Security.Cryptography.SHA256]::Create()
    $Stream = [IO.File]::OpenRead($ArchivePath)
    try {
        $Actual = ([BitConverter]::ToString($Sha256.ComputeHash($Stream)) -replace '-', '').ToLowerInvariant()
    }
    finally {
        $Stream.Dispose()
        $Sha256.Dispose()
    }
    if ($Expected -ne $Actual) {
        Fail "checksum verification failed for $ArchiveName"
    }
    Write-Host "Checksum verified."

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::ExtractToDirectory($ArchivePath, $WorkDir)
    $PayloadDir = Join-Path $WorkDir "uni-edit-$BareVersion-$Target"
    $InnerInstaller = Join-Path $PayloadDir "install.ps1"
    if (-not (Test-Path -LiteralPath $InnerInstaller -PathType Leaf)) {
        Fail "archive is missing install.ps1"
    }
    & $InnerInstaller -Prefix $Prefix

    $BinDir = Join-Path $Prefix "bin"
    $UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
    $OnPath = ($UserPath -split ';' | Where-Object { $_ -eq $BinDir }).Count -gt 0
    if (-not $OnPath) {
        $Answer = "no"
        if ($Yes) {
            $Answer = "yes"
        }
        elseif (-not $NoModifyPath) {
            $Reply = $null
            try {
                $Reply = Read-Host "Add $BinDir to the user PATH? [Y/n]"
            }
            catch {
                $Reply = $null
            }
            if ($null -ne $Reply -and $Reply -notmatch '^(n|no)$') {
                $Answer = "yes"
            }
        }
        if ($Answer -eq "yes") {
            $NewPath = if ($UserPath) { "$UserPath;$BinDir" } else { $BinDir }
            [Environment]::SetEnvironmentVariable("Path", $NewPath, "User")
            $env:Path = "$env:Path;$BinDir"
            Write-Host "User PATH updated; new terminals will pick it up automatically."
        }
        else {
            Write-Host "PATH was not modified. To use uni-edit, add: $BinDir"
        }
    }

    $Installed = & (Join-Path $BinDir "uni-edit.exe") --version
    Write-Host ""
    Write-Host "uni-edit installed: $Installed"
    Write-Host "Get started inside a repository:"
    Write-Host "  uni-edit init --scan"
}
finally {
    Remove-Item -LiteralPath $WorkDir -Recurse -Force -ErrorAction SilentlyContinue
}
