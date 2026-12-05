[CmdletBinding(DefaultParameterSetName = "Install")]
param(
    [Parameter()]
    [string]$Prefix = (Join-Path $env:LOCALAPPDATA "Programs\uni-edit"),

    [Parameter(Mandatory = $true, ParameterSetName = "Rollback")]
    [string]$Rollback,

    [Parameter(Mandatory = $true, ParameterSetName = "List")]
    [switch]$List,

    [Parameter(ParameterSetName = "Help")]
    [switch]$Help
)

$ErrorActionPreference = "Stop"
$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$VersionsRoot = Join-Path $Prefix "lib\uni-edit"
$StableBin = Join-Path $Prefix "bin\uni-edit.exe"
$StableMcp = Join-Path $Prefix "bin\uni-edit-mcp.exe"
$StableShare = Join-Path $Prefix "share\uni-edit"
$CurrentFile = Join-Path $VersionsRoot "CURRENT"
$Utf8NoBom = New-Object System.Text.UTF8Encoding($false)

function Fail([string]$Message) {
    throw "uni-edit installer: $Message"
}

function Show-Usage {
    @"
Install, inspect, or roll back a versioned uni-edit native payload.

Usage:
  .\install.ps1 [-Prefix PREFIX]
  .\install.ps1 -List [-Prefix PREFIX]
  .\install.ps1 -Rollback VERSION-TARGET [-Prefix PREFIX]

The default prefix is %LOCALAPPDATA%\Programs\uni-edit. The installer never
edits PATH, downloads code, removes older payloads, or falls back to Python.
"@
}

function Validate-Id([string]$Identifier) {
    if ([string]::IsNullOrWhiteSpace($Identifier) -or $Identifier -notmatch '^[A-Za-z0-9._-]+$') {
        Fail "invalid payload identifier: $Identifier"
    }
}

function Get-PayloadPath([string]$Identifier) {
    Join-Path $VersionsRoot $Identifier
}

function Read-FirstLine([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        return $null
    }
    $reader = [IO.File]::OpenText($Path)
    try {
        return $reader.ReadLine()
    }
    finally {
        $reader.Dispose()
    }
}

function Validate-Payload([string]$Identifier) {
    Validate-Id $Identifier
    $candidate = Get-PayloadPath $Identifier
    if (-not (Test-Path -LiteralPath $candidate -PathType Container)) {
        Fail "payload is not installed: $Identifier"
    }
    $marker = Read-FirstLine (Join-Path $candidate ".complete")
    if ($marker -ne $Identifier) {
        Fail "payload is incomplete or has a mismatched marker: $Identifier"
    }
    if (-not (Test-Path -LiteralPath (Join-Path $candidate "bin\uni-edit.exe") -PathType Leaf)) {
        Fail "payload binary is missing: $Identifier"
    }
    if (-not (Test-Path -LiteralPath (Join-Path $candidate "bin\uni-edit-mcp.exe") -PathType Leaf)) {
        Fail "payload typed server is missing: $Identifier"
    }
    if (-not (Test-Path -LiteralPath (Join-Path $candidate "share\uni-edit") -PathType Container)) {
        Fail "payload adapter bundle is missing: $Identifier"
    }
}

function Ensure-ManagedStablePaths {
    $hasBin = Test-Path -LiteralPath $StableBin
    $hasMcp = Test-Path -LiteralPath $StableMcp
    $hasShare = Test-Path -LiteralPath $StableShare
    if (($hasBin -or $hasMcp -or $hasShare) -and -not (Test-Path -LiteralPath $CurrentFile -PathType Leaf)) {
        Fail "refusing to replace stable paths without a managed CURRENT record"
    }
    if (Test-Path -LiteralPath $CurrentFile -PathType Leaf) {
        $current = Read-FirstLine $CurrentFile
        Validate-Payload $current
            if ($hasBin -and -not (Test-Path -LiteralPath $StableBin -PathType Leaf)) {
            Fail "stable binary path is not a file: $StableBin"
        }
        if ($hasMcp -and -not (Test-Path -LiteralPath $StableMcp -PathType Leaf)) {
            Fail "stable typed server path is not a file: $StableMcp"
        }
        if ($hasShare -and -not (Test-Path -LiteralPath $StableShare -PathType Container)) {
            Fail "stable share path is not a directory: $StableShare"
        }
    }
}

function Remove-ExactPath([string]$Path) {
    if (Test-Path -LiteralPath $Path) {
        Remove-Item -LiteralPath $Path -Recurse -Force
    }
}

# Scratch and backup paths are removed when possible and reported when not.
# Windows lets the installer rename a running executable but not delete it, so
# the copy of a server that a host still runs outlives the switch.
function Remove-Leftover([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) {
        return $true
    }
    try {
        Remove-Item -LiteralPath $Path -Recurse -Force -ErrorAction Stop
        return $true
    }
    catch {
        return $false
    }
}

# Notes for the operator are plain stderr lines. Write-Warning is localized
# and word-wrapped by Windows PowerShell 5.1, which splits long paths.
function Write-Notice([string]$Message) {
    [Console]::Error.WriteLine("uni-edit installer: warning: $Message")
}

# Backups that an earlier run had to leave because their process was running.
function Remove-StaleBackups([string]$Directory, [string]$NamePattern) {
    if (-not (Test-Path -LiteralPath $Directory -PathType Container)) {
        return
    }
    foreach ($entry in Get-ChildItem -LiteralPath $Directory -Force) {
        if ($entry.Name -match $NamePattern) {
            Remove-Leftover $entry.FullName | Out-Null
        }
    }
}

function Switch-Payload([string]$Identifier) {
    Validate-Payload $Identifier
    Ensure-ManagedStablePaths

    $selected = Get-PayloadPath $Identifier
    $sourceBin = Join-Path $selected "bin\uni-edit.exe"
    $sourceMcp = Join-Path $selected "bin\uni-edit-mcp.exe"
    $sourceShare = Join-Path $selected "share\uni-edit"
    $binDir = Split-Path -Parent $StableBin
    $shareDir = Split-Path -Parent $StableShare
    [IO.Directory]::CreateDirectory($binDir) | Out-Null
    [IO.Directory]::CreateDirectory($shareDir) | Out-Null
    [IO.Directory]::CreateDirectory($VersionsRoot) | Out-Null
    Remove-StaleBackups $binDir '^\.uni-edit(-mcp)?\.[0-9]+-[0-9a-f]{32}\.backup$'
    Remove-StaleBackups $shareDir '^\.uni-edit\.[0-9]+-[0-9a-f]{32}\.backup$'

    $token = "$PID-$([Guid]::NewGuid().ToString('N'))"
    $tempBin = Join-Path $binDir ".uni-edit.$token.tmp"
    $tempMcp = Join-Path $binDir ".uni-edit-mcp.$token.tmp"
    $tempShare = Join-Path $shareDir ".uni-edit.$token.tmp"
    $backupBin = Join-Path $binDir ".uni-edit.$token.backup"
    $backupMcp = Join-Path $binDir ".uni-edit-mcp.$token.backup"
    $backupShare = Join-Path $shareDir ".uni-edit.$token.backup"
    $tempCurrent = Join-Path $VersionsRoot ".CURRENT.$token.tmp"
    $priorCurrent = Read-FirstLine $CurrentFile
    $movedBinBackup = $false
    $movedMcpBackup = $false
    $movedShareBackup = $false
    $publishedBin = $false
    $publishedMcp = $false
    $publishedShare = $false
    $inUse = @()

    try {
        Copy-Item -LiteralPath $sourceBin -Destination $tempBin
        Copy-Item -LiteralPath $sourceMcp -Destination $tempMcp
        Copy-Item -LiteralPath $sourceShare -Destination $tempShare -Recurse
        [IO.File]::WriteAllText($tempCurrent, $Identifier + [Environment]::NewLine, $Utf8NoBom)

        if (Test-Path -LiteralPath $StableBin) {
            Move-Item -LiteralPath $StableBin -Destination $backupBin
            $movedBinBackup = $true
        }
        if (Test-Path -LiteralPath $StableMcp) {
            Move-Item -LiteralPath $StableMcp -Destination $backupMcp
            $movedMcpBackup = $true
        }
        if (Test-Path -LiteralPath $StableShare) {
            Move-Item -LiteralPath $StableShare -Destination $backupShare
            $movedShareBackup = $true
        }

        Move-Item -LiteralPath $tempBin -Destination $StableBin
        $publishedBin = $true
        Move-Item -LiteralPath $tempMcp -Destination $StableMcp
        $publishedMcp = $true
        Move-Item -LiteralPath $tempShare -Destination $StableShare
        $publishedShare = $true
        Move-Item -LiteralPath $tempCurrent -Destination $CurrentFile -Force
    }
    catch {
        if ($publishedShare) {
            Remove-ExactPath $StableShare
        }
        if ($publishedMcp) {
            Remove-ExactPath $StableMcp
        }
        if ($publishedBin) {
            Remove-ExactPath $StableBin
        }
        if ($movedShareBackup -and (Test-Path -LiteralPath $backupShare)) {
            Move-Item -LiteralPath $backupShare -Destination $StableShare
            $movedShareBackup = $false
        }
        if ($movedMcpBackup -and (Test-Path -LiteralPath $backupMcp)) {
            Move-Item -LiteralPath $backupMcp -Destination $StableMcp
            $movedMcpBackup = $false
        }
        if ($movedBinBackup -and (Test-Path -LiteralPath $backupBin)) {
            Move-Item -LiteralPath $backupBin -Destination $StableBin
            $movedBinBackup = $false
        }
        if ($null -eq $priorCurrent) {
            Remove-ExactPath $CurrentFile
        }
        else {
            [IO.File]::WriteAllText($CurrentFile, $priorCurrent + [Environment]::NewLine, $Utf8NoBom)
        }
        throw
    }
    finally {
        foreach ($path in @($tempBin, $tempMcp, $tempShare, $tempCurrent, $backupBin, $backupMcp, $backupShare)) {
            if (-not (Remove-Leftover $path)) {
                $inUse += $path
            }
        }
    }

    # The switch is complete here. A copy that could not be deleted is not a
    # failure: name it and say what the operator has to do.
    Write-Output "uni-edit $Identifier selected at $StableBin"
    foreach ($path in $inUse) {
        Write-Notice "$path is still in use by a running process and was left in place; the next install or rollback removes it."
    }
    if ($inUse -contains $backupMcp) {
        Write-Notice "MCP hosts that are running keep the previous build until they restart their uni-edit server."
    }
}

function Install-Payload {
    $versionFile = Join-Path $ScriptDir "VERSION"
    $targetFile = Join-Path $ScriptDir "TARGET"
    $version = Read-FirstLine $versionFile
    $target = Read-FirstLine $targetFile
    if ([string]::IsNullOrWhiteSpace($version)) {
        Fail "archive VERSION is missing"
    }
    if ([string]::IsNullOrWhiteSpace($target)) {
        Fail "archive TARGET is missing"
    }
    $identifier = "$version-$target"
    Validate-Id $identifier

    $sourceBin = Join-Path $ScriptDir "bin\uni-edit.exe"
    $sourceMcp = Join-Path $ScriptDir "bin\uni-edit-mcp.exe"
    $sourceShare = Join-Path $ScriptDir "share\uni-edit"
    if (-not (Test-Path -LiteralPath $sourceBin -PathType Leaf)) {
        Fail "archive native binary is missing"
    }
    if (-not (Test-Path -LiteralPath $sourceMcp -PathType Leaf)) {
        Fail "archive typed server is missing"
    }
    if (-not (Test-Path -LiteralPath $sourceShare -PathType Container)) {
        Fail "archive adapter bundle is missing"
    }

    [IO.Directory]::CreateDirectory($VersionsRoot) | Out-Null
    $finalPath = Get-PayloadPath $identifier
    if (Test-Path -LiteralPath $finalPath) {
        Validate-Payload $identifier
    }
    else {
        $stagePath = Join-Path $VersionsRoot ".stage-$identifier-$PID-$([Guid]::NewGuid().ToString('N'))"
        try {
            [IO.Directory]::CreateDirectory((Join-Path $stagePath "bin")) | Out-Null
            [IO.Directory]::CreateDirectory((Join-Path $stagePath "share")) | Out-Null
            Copy-Item -LiteralPath $sourceBin -Destination (Join-Path $stagePath "bin\uni-edit.exe")
            Copy-Item -LiteralPath $sourceMcp -Destination (Join-Path $stagePath "bin\uni-edit-mcp.exe")
            Copy-Item -LiteralPath $sourceShare -Destination (Join-Path $stagePath "share\uni-edit") -Recurse
            [IO.File]::WriteAllText(
                (Join-Path $stagePath ".complete"),
                $identifier + [Environment]::NewLine,
                $Utf8NoBom
            )
            Move-Item -LiteralPath $stagePath -Destination $finalPath
        }
        finally {
            Remove-ExactPath $stagePath
        }
    }
    Switch-Payload $identifier
}

function List-Payloads {
    $current = Read-FirstLine $CurrentFile
    $found = $false
    if (Test-Path -LiteralPath $VersionsRoot -PathType Container) {
        foreach ($candidate in Get-ChildItem -LiteralPath $VersionsRoot -Directory | Sort-Object Name) {
            $marker = Read-FirstLine (Join-Path $candidate.FullName ".complete")
            if ($marker -ne $candidate.Name) {
                continue
            }
            $found = $true
            if ($candidate.Name -eq $current) {
                Write-Output "* $($candidate.Name)"
            }
            else {
                Write-Output "  $($candidate.Name)"
            }
        }
    }
    if (-not $found) {
        Write-Output "no complete uni-edit payloads installed under $VersionsRoot"
    }
}

if ($Help) {
    Show-Usage
    exit 0
}

# [IO.Path]::IsPathFullyQualified exists in PowerShell 7 but not in Windows
# PowerShell 5.1, which runs only on Windows: there a fully qualified path
# starts with a drive and a separator or with a UNC or device prefix.
function Test-FullyQualifiedPath([string]$Path) {
    if ([IO.Path].GetMethod("IsPathFullyQualified", [Type[]]@([string]))) {
        return [IO.Path]::IsPathFullyQualified($Path)
    }
    return ($Path -match '^[A-Za-z]:[\\/]') -or ($Path -match '^[\\/]{2}[^\\/]')
}

if (-not (Test-FullyQualifiedPath $Prefix)) {
    Fail "-Prefix must be an absolute path: $Prefix"
}
if ([IO.Path]::GetFullPath($Prefix) -eq [IO.Path]::GetPathRoot([IO.Path]::GetFullPath($Prefix))) {
    Fail "refusing to install into a filesystem root"
}

switch ($PSCmdlet.ParameterSetName) {
    "Install" { Install-Payload }
    "Rollback" { Switch-Payload $Rollback }
    "List" { List-Payloads }
    "Help" { Show-Usage }
    default { Fail "internal parameter-set error" }
}
