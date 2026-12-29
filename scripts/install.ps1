param(
    [string]$Dir = "",
    [string]$Version = "",
    [string]$Arch = "",
    [switch]$NoInit
)

$ErrorActionPreference = "Stop"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$Repo = "psymariux/Lodatium"

if ([string]::IsNullOrWhiteSpace($Dir)) {
    if (-not [string]::IsNullOrWhiteSpace($env:LODATIUM_DIR)) {
        $Dir = $env:LODATIUM_DIR
    } else {
        $Dir = ".\lodatium-server"
    }
}

if ([string]::IsNullOrWhiteSpace($Version)) {
    if (-not [string]::IsNullOrWhiteSpace($env:LODATIUM_VERSION)) {
        $Version = $env:LODATIUM_VERSION
    } else {
        $Version = "latest"
    }
}

if ([string]::IsNullOrWhiteSpace($Arch) -and -not [string]::IsNullOrWhiteSpace($env:LODATIUM_ARCH)) {
    $Arch = $env:LODATIUM_ARCH
}

function Get-LodatiumHeaders {
    $headers = @{
        "Accept"     = "application/vnd.github+json"
        "User-Agent" = "Lodatium-Installer"
    }
    if (-not [string]::IsNullOrWhiteSpace($env:GITHUB_TOKEN)) {
        $headers["Authorization"] = "Bearer $($env:GITHUB_TOKEN)"
    }
    return $headers
}

function Get-LodatiumArch {
    param([string]$Override)

    if (-not [string]::IsNullOrWhiteSpace($Override)) {
        if ($Override -notin @("X64", "X64-v3", "ARM64")) {
            throw "Invalid architecture override: $Override (expected X64, X64-v3, or ARM64)"
        }
        return $Override
    }

    $procArch = $env:PROCESSOR_ARCHITECTURE
    if ($env:PROCESSOR_ARCHITEW6432) {
        $procArch = $env:PROCESSOR_ARCHITEW6432
    }

    if ($procArch -eq "ARM64") {
        return "ARM64"
    }

    try {
        $avx2 = [System.Runtime.Intrinsics.X86.Avx2]::IsSupported
        $bmi2 = [System.Runtime.Intrinsics.X86.Bmi2]::IsSupported
        $fma  = [System.Runtime.Intrinsics.X86.Fma]::IsSupported
        if ($avx2 -and $bmi2 -and $fma) {
            return "X64-v3"
        }
    } catch {
        # PowerShell 5.1 (.NET Framework) does not expose System.Runtime.Intrinsics.
    }

    return "X64"
}

$Headers = Get-LodatiumHeaders
$SelectedArch = Get-LodatiumArch -Override $Arch

if ($Version -eq "latest") {
    $Releases = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases?per_page=20" -Headers $Headers
    $Published = @($Releases | Where-Object { -not $_.draft })
    if ($Published.Count -eq 0) {
        throw "No published releases found for $Repo"
    }
    $Release = $Published | Where-Object { $_.tag_name -ne "canary" -and $_.tag_name -ne "nightly" } | Select-Object -First 1
    if ($null -eq $Release) {
        $Release = $Published | Select-Object -First 1
    }
} else {
    $EncodedTag = [Uri]::EscapeDataString($Version)
    $Release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/tags/$EncodedTag" -Headers $Headers
}

$Tag = $Release.tag_name
$AssetName = "lodatium-$SelectedArch-Windows.exe"
$Asset = $Release.assets | Where-Object { $_.name -eq $AssetName } | Select-Object -First 1

if ($null -eq $Asset -and $SelectedArch -eq "X64-v3") {
    $SelectedArch = "X64"
    $AssetName = "lodatium-X64-Windows.exe"
    $Asset = $Release.assets | Where-Object { $_.name -eq $AssetName } | Select-Object -First 1
}

if ($null -eq $Asset) {
    throw "Release $Tag does not contain $AssetName"
}

New-Item -ItemType Directory -Path $Dir -Force | Out-Null
$ResolvedDir = (Resolve-Path -Path $Dir).Path
$TmpBin = Join-Path $ResolvedDir (".lodatium-" + [Guid]::NewGuid().ToString("N") + ".exe")
$TmpSum = $null

try {
    Write-Host "Downloading Lodatium $Tag ($AssetName)..."
    Invoke-WebRequest -Uri $Asset.browser_download_url -OutFile $TmpBin -UseBasicParsing

    $SumAsset = $Release.assets | Where-Object { $_.name -eq "checksums.sha256" } | Select-Object -First 1
    if ($null -ne $SumAsset) {
        $TmpSum = Join-Path $ResolvedDir (".checksums-" + [Guid]::NewGuid().ToString("N") + ".sha256")
        Invoke-WebRequest -Uri $SumAsset.browser_download_url -OutFile $TmpSum -UseBasicParsing
        $ExpectedHash = $null
        foreach ($line in Get-Content -Path $TmpSum) {
            if ($line -match "^\s*([0-9a-fA-F]{64})\s+\*?(.+?)\s*$") {
                if ($Matches[2] -eq $AssetName) {
                    $ExpectedHash = $Matches[1].ToLowerInvariant()
                    break
                }
            }
        }
        if ([string]::IsNullOrWhiteSpace($ExpectedHash)) {
            throw "checksums.sha256 has no entry for $AssetName"
        }
        $ActualHash = (Get-FileHash -Path $TmpBin -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($ExpectedHash -ne $ActualHash) {
            throw "SHA-256 mismatch for ${AssetName}: expected $ExpectedHash, got $ActualHash"
        }
        Write-Host "SHA-256 verified ($ActualHash)."
    } else {
        Write-Warning "Release $Tag has no checksums.sha256; skipping checksum verification."
    }

    $TargetBin = Join-Path $ResolvedDir "lodatium.exe"
    Move-Item -Path $TmpBin -Destination $TargetBin -Force
    $TmpBin = $null

    $ConfigPath = Join-Path $ResolvedDir "lodatium.toml"
    if (-not $NoInit -and -not (Test-Path -Path $ConfigPath)) {
        Write-Host "Initializing lodatium.toml in $ResolvedDir..."
        Push-Location $ResolvedDir
        try {
            & $TargetBin --init-settings
        } finally {
            Pop-Location
        }
    }

    Write-Host ""
    Write-Host "Installed Lodatium $Tag ($AssetName) to $TargetBin"
    Write-Host "Start the server with:"
    Write-Host "  cd `"$ResolvedDir`"; .\lodatium.exe"
} finally {
    if ($null -ne $TmpBin -and (Test-Path -Path $TmpBin)) {
        Remove-Item -Path $TmpBin -Force -ErrorAction SilentlyContinue
    }
    if ($null -ne $TmpSum -and (Test-Path -Path $TmpSum)) {
        Remove-Item -Path $TmpSum -Force -ErrorAction SilentlyContinue
    }
}
